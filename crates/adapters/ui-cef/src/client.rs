//! The side of the game: a [`UiBackend`] whose browser runs in another process (ui.md §1).
//!
//! Nothing that comes from there is believed. Every frame has a limit ([`crate::wire`]), a helper has
//! a time to start and has to say each second that it still works, and one that hangs, dies or talks
//! nonsense is ended, which costs the pages and never the game. No call of the backend waits for the
//! helper: starting, reading and writing have threads of their own.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use sixm_telemetry::{Clock, MonotonicUs};
use sixm_ui::bridge::{CallbackError, reply};
use sixm_ui::{
    CallbackName, CefInstallInfo, CssRect, CssSize, Error, PageDescriptor, PageFailure, PageId,
    Paint, Payload, Result, TextureToken, UiBackend, UiConfig, UiEvent, UiInput,
};
use tracing::level_filters::LevelFilter;

use crate::config::log_severity;
use crate::wire::{self, FromHelper, MAX_BODY, PROTOCOL, ToHelper};

/// How long a helper may take until its host page is there.
const START_US: i64 = 10_000_000;
/// How long a helper that started may say nothing. It says something each second.
const SILENCE_US: i64 = 5_000_000;
/// Frames that may wait in either direction. A helper that lags more is as good as dead.
const QUEUE: usize = 256;
/// Pieces of files that may wait to be written. The rest of the queue stays free for the game.
const FILE_PIECES: usize = 8;
/// Questions of one page that may wait for an answer.
const MOST_QUESTIONS: usize = 64;
/// The longest path a helper may ask for, and the most of its words that go into the log.
pub(crate) const MOST_TEXT: usize = 512;

/// Lines of the helper that go into the log in a second: a page can write as many as it likes.
const LINES_PER_SEC: u32 = 10;

/// The log of the pages, at a bounded rate.
#[derive(Debug, Default)]
struct Lines {
    /// When this second began, and how many lines came in it.
    since: i64,
    came: u32,
}

impl Lines {
    fn write(&mut self, text: &str, now: i64) {
        if let Some(left_out) = self.begin(now) {
            tracing::info!(left_out, "lines of the pages were left out");
        }
        if self.take() {
            tracing::info!(text = ?clipped(text), "from a page");
        }
    }

    /// Starts the next second when it is due, and says how many lines the last one left out.
    fn begin(&mut self, now: i64) -> Option<u32> {
        if now - self.since < 1_000_000 {
            return None;
        }
        self.since = now;
        let came = std::mem::take(&mut self.came);
        came.checked_sub(LINES_PER_SEC).filter(|it| *it > 0)
    }

    fn take(&mut self) -> bool {
        self.came = self.came.saturating_add(1);
        self.came <= LINES_PER_SEC
    }
}

/// Starts helpers. It runs on a thread of its own, so it may take its time.
pub trait Launch: Send + Sync + 'static {
    /// Checks the bundle and starts its helper.
    fn launch(&self) -> io::Result<Connection>;

    /// The helper that started speaks `found` of the protocol, not ours: its bundle has to be
    /// repaired.
    fn wrong_protocol(&self, _found: u32) {}
}

/// A helper that was started.
pub struct Connection {
    /// What it says.
    pub from_helper: Box<dyn Read + Send>,
    /// What it hears.
    pub to_helper: Box<dyn Write + Send>,
    /// Dropping it ends the helper and every process it started. Both streams then end.
    pub process: Box<dyn HelperProcess>,
}

/// A handle of this process. Dropping it closes it.
pub trait SharedHandle: Send {
    /// Its value.
    fn value(&self) -> u32;
}

/// A helper that runs. Dropping it ends it.
pub trait HelperProcess: Send {
    /// A handle of this process for what `handle` of the helper's names.
    fn duplicate(&self, handle: u32) -> io::Result<Box<dyn SharedHandle>>;
}

/// The LUID of the adapter the game draws with, `None` until that is known. A helper starts only
/// once it is. It has to answer without waiting.
pub type GameAdapter = fn() -> Option<u64>;

/// How often the adapter is looked for.
const ADAPTER_EVERY: Duration = Duration::from_millis(20);

/// Where the bytes of the packages are. The client verified them; the helper never learns where they
/// lie on disk.
pub trait Files: Send + Sync + 'static {
    /// A file of the package of `resource`, which the page of it declares.
    fn read(&self, resource: &str, path: &str) -> Option<Vec<u8>>;
}

/// What a page may have served to it.
struct Package {
    resource: String,
    files: Vec<String>,
}

type Packages = Arc<Mutex<HashMap<u32, Package>>>;

/// Numbers of textures in this process. None is used again, also not by another helper.
static TOKENS: AtomicU64 = AtomicU64::new(1);
/// Textures of the view that a helper has at once: it paints one while the game reads the other.
const MOST_TEXTURES: usize = 2;

/// A texture of the helper's, with this process's handle of it.
struct Texture {
    /// The helper's number of it.
    number: u64,
    shared: Box<dyn SharedHandle>,
    /// The service was told of a picture in it and has not given it back.
    out: bool,
    /// The helper still has it.
    live: bool,
}

/// What the reader of a helper hands to the game.
enum Incoming {
    Said(FromHelper, Vec<u8>),
    /// The conversation is over, and why.
    Gone(String),
}

/// A frame on its way to the writer. It was checked before it was queued.
struct Outgoing {
    bytes: Vec<u8>,
    /// Whether it is a piece of a file, of which only a few may wait.
    is_piece: bool,
}

enum Process {
    Starting,
    /// Dropping it ends the helper.
    Runs {
        process: Box<dyn HelperProcess>,
    },
    Ended,
}

/// One helper. Dropping it ends it.
struct Helper {
    process: Arc<Mutex<Process>>,
    to: SyncSender<Outgoing>,
    from: Receiver<Incoming>,
    /// When it was last heard of, and when it was started.
    heard: Arc<AtomicI64>,
    started: MonotonicUs,
    /// Whether its host page is there.
    is_loaded: bool,
}

impl Drop for Helper {
    fn drop(&mut self) {
        *lock(&self.process) = Process::Ended;
    }
}

struct Page {
    /// Questions of the page that wait for their scripts.
    questions: Vec<u32>,
}

/// The browser of the pages, in a helper process.
pub struct CefBackend {
    launcher: Arc<dyn Launch>,
    files: Arc<dyn Files>,
    adapter: GameAdapter,
    clock: Arc<dyn Clock>,
    helper: Option<Helper>,
    pages: HashMap<u32, Page>,
    /// The page that has the keyboard and the mouse.
    focused: Option<u32>,
    packages: Packages,
    /// Those of the helper, and those of one that is gone until the service gives them back, by
    /// their tokens.
    textures: BTreeMap<u64, Texture>,
    /// The pages that are shown.
    shown: BTreeSet<u32>,
    /// How many `Show` and `Resize` the helper was sent.
    changes: u32,
    /// A picture painted before the helper had handled this many is of something that is gone.
    stale_before: u32,
    /// When a picture painted on the CPU was last logged.
    cpu_paint: Option<MonotonicUs>,
    /// The size and scale of the picture, for a helper that starts.
    viewport: Option<(CssSize, f32)>,
    max_fps: u32,
    max_message_bytes: usize,
    sent: u32,
    /// Why the helper is to be ended at the next look.
    broken: Option<&'static str>,
    is_over: bool,
}

impl CefBackend {
    /// Nothing runs before [`start`](UiBackend::start).
    pub fn new(
        launcher: Arc<dyn Launch>,
        files: Arc<dyn Files>,
        adapter: GameAdapter,
        clock: Arc<dyn Clock>,
    ) -> Self {
        let config = UiConfig::default();
        Self {
            launcher,
            files,
            adapter,
            clock,
            helper: None,
            pages: HashMap::new(),
            focused: None,
            packages: Packages::default(),
            textures: BTreeMap::new(),
            shown: BTreeSet::new(),
            changes: 0,
            stale_before: 0,
            cpu_paint: None,
            viewport: None,
            max_fps: config.max_fps,
            max_message_bytes: config.max_message_bytes,
            sent: 0,
            broken: None,
            is_over: false,
        }
    }

    /// Hands a frame to the writer. Without a helper it is dropped: its end is an event that the
    /// service has not seen yet. A frame that is too long is our mistake, so it is the error of the
    /// call that made it, and the helper never sees it.
    fn tell(&mut self, header: ToHelper, body: &[u8]) -> Result<()> {
        let bytes =
            wire::frame(&header, body).map_err(|error| Error::Backend(error.to_string()))?;
        let Some(helper) = &self.helper else {
            return Ok(());
        };
        let frame = Outgoing {
            bytes,
            is_piece: false,
        };
        // A writer that is gone has said so itself.
        if let Err(TrySendError::Full(_)) = helper.to.try_send(frame) {
            self.broken = Some("it does not read");
        }
        Ok(())
    }

    /// Ends the helper, and tells the service what it lost.
    fn end(&mut self, why: &str, events: &mut Vec<UiEvent>) {
        let Some(helper) = self.helper.take() else {
            return;
        };
        tracing::warn!(why, "the browser of the pages is ended");
        self.forget();
        events.push(if helper.is_loaded {
            UiEvent::Crashed { page: PageId::HOST }
        } else {
            UiEvent::PageFailed {
                page: PageId::HOST,
                reason: PageFailure::LoadError(why.to_owned()),
            }
        });
    }

    fn forget(&mut self) {
        self.pages.clear();
        self.focused = None;
        self.shown.clear();
        (self.changes, self.stale_before) = (0, 0);
        // The service gives back what it has, and the handle goes then: the game may still read it.
        self.textures.retain(|_, it| {
            it.live = false;
            it.out
        });
        lock(&self.packages).clear();
        self.broken = None;
    }

    /// Takes one frame of the helper. An error ends it.
    fn take(
        &mut self,
        said: FromHelper,
        body: Vec<u8>,
        events: &mut Vec<UiEvent>,
    ) -> std::result::Result<(), &'static str> {
        let Some(helper) = &mut self.helper else {
            return Ok(());
        };
        // What it says of a page that is gone came too late, and is nothing.
        match said {
            FromHelper::Loaded { page: 0 } => {
                if !std::mem::replace(&mut helper.is_loaded, true) {
                    events.push(UiEvent::PageLoaded { page: PageId::HOST });
                }
            }
            FromHelper::Loaded { page } if self.pages.contains_key(&page) => {
                events.push(UiEvent::PageLoaded {
                    page: PageId::new(page),
                });
            }
            // The client goes on without pages, and the service says why, once.
            FromHelper::Failed { page: 0, detail }
                if !helper.is_loaded
                    && [wire::NO_SANDBOX, wire::NO_USER_NAMESPACES].contains(&detail.as_str()) =>
            {
                self.helper = None;
                self.forget();
                let reason = if detail == wire::NO_SANDBOX {
                    PageFailure::SandboxNotEnforced
                } else {
                    PageFailure::UserNamespacesForbidden
                };
                events.push(UiEvent::PageFailed {
                    page: PageId::HOST,
                    reason,
                });
            }
            FromHelper::Failed { page: 0, detail } => {
                tracing::warn!(detail = ?clipped(&detail), "the browser cannot run");
                return Err("the browser says it cannot run");
            }
            FromHelper::Failed { page, detail } if self.pages.contains_key(&page) => {
                events.push(UiEvent::PageFailed {
                    page: PageId::new(page),
                    reason: PageFailure::LoadError(clipped(&detail).to_owned()),
                });
            }
            FromHelper::Crashed { page: 0 } => return Err("the host page crashed"),
            FromHelper::Crashed { page } if self.pages.contains_key(&page) => {
                events.push(UiEvent::Crashed {
                    page: PageId::new(page),
                });
            }
            FromHelper::CpuPaint { page } if page == 0 || self.pages.contains_key(&page) => {
                let now = self.clock.monotonic_us();
                if self
                    .cpu_paint
                    .is_none_or(|last| now.0 - last.0 >= 1_000_000)
                {
                    self.cpu_paint = Some(now);
                    tracing::warn!("the browser paints on the CPU, which is not shown");
                }
                // Each one is counted.
                events.push(UiEvent::CpuPaintDropped {
                    page: PageId::new(page),
                });
            }
            FromHelper::Painted {
                texture,
                handle,
                number,
                after,
            } => return self.painted(texture, handle, number, after, events),
            FromHelper::Dropped { texture } => {
                self.textures.retain(|_, it| {
                    if it.live && it.number == texture {
                        it.live = false;
                        return it.out;
                    }
                    true
                });
                // The copy of the handle is made: the helper may close its own.
                let _ = self.tell(ToHelper::Release { texture }, &[]);
            }
            // Only of the page that has the focus now: an answer of the last one comes too late.
            FromHelper::Renewed { page }
                if self.focused == Some(page) && self.pages.contains_key(&page) =>
            {
                events.push(UiEvent::FocusRenewed {
                    page: PageId::new(page),
                });
            }
            FromHelper::Callback {
                request,
                page,
                name,
            } => return self.asked(page, request, name, body, events),
            // The reader answers these itself.
            FromHelper::Hello { .. }
            | FromHelper::Alive
            | FromHelper::Log { .. }
            | FromHelper::File { .. } => {
                return Err("it says what it may not say now");
            }
            FromHelper::Loaded { .. }
            | FromHelper::Failed { .. }
            | FromHelper::Crashed { .. }
            | FromHelper::CpuPaint { .. }
            | FromHelper::Renewed { .. } => {}
        }
        Ok(())
    }

    /// The view is in a texture of the helper's. Nothing but its number is believed: what the
    /// handle opens is checked by whoever opens it.
    fn painted(
        &mut self,
        texture: u64,
        handle: u32,
        number: u32,
        after: u32,
        events: &mut Vec<UiEvent>,
    ) -> std::result::Result<(), &'static str> {
        let mut live = self.textures.iter().filter(|(_, it)| it.live);
        let known = live.find_map(|(token, it)| (it.number == texture).then_some(*token));
        let token = match known {
            Some(token) => token,
            None => self.take_texture(texture, handle)?,
        };
        let Some(it) = self.textures.get_mut(&token) else {
            return Ok(());
        };
        if it.out {
            return Err("it paints into a texture that the game has");
        }
        if after < self.stale_before {
            let _ = self.tell(ToHelper::Release { texture }, &[]);
            return Ok(());
        }
        it.out = true;
        let handle = it.shared.value();
        if let Some(texture) = TextureToken::from_u64(token) {
            events.push(UiEvent::Painted {
                page: PageId::HOST,
                paint: Paint {
                    texture,
                    handle,
                    number,
                },
            });
        }
        Ok(())
    }

    /// Makes this process's handle of a texture that the helper names for the first time, and gives
    /// it a token.
    fn take_texture(&mut self, number: u64, handle: u32) -> std::result::Result<u64, &'static str> {
        if self.textures.values().filter(|it| it.live).count() >= MOST_TEXTURES {
            return Err("it keeps more than two textures");
        }
        // The host takes 0 for its own test picture.
        if handle == 0 {
            return Err("it shares a texture without a handle");
        }
        let shared = self
            .helper
            .as_ref()
            .and_then(|helper| match &*lock(&helper.process) {
                Process::Runs { process } => process.duplicate(handle).ok(),
                _ => None,
            });
        let shared = shared.ok_or("its texture cannot be taken")?;
        let token = TOKENS.fetch_add(1, Ordering::Relaxed);
        let texture = Texture {
            number,
            shared,
            out: false,
            live: true,
        };
        self.textures.insert(token, texture);
        Ok(token)
    }

    /// A page asks its script. What the page chose is refused to the page; a number that the helper
    /// uses twice ends it.
    fn asked(
        &mut self,
        page: u32,
        request: u32,
        name: String,
        body: Vec<u8>,
        events: &mut Vec<UiEvent>,
    ) -> std::result::Result<(), &'static str> {
        let Some(it) = self.pages.get_mut(&page) else {
            return Ok(());
        };
        if it.questions.contains(&request) {
            return Err("it asks two questions with one number");
        }
        let refusal = if body.len() > self.max_message_bytes {
            Some(CallbackError::InvalidPayload("the message is too long"))
        } else if it.questions.len() >= MOST_QUESTIONS {
            Some(CallbackError::Busy)
        } else {
            None
        };
        let refusal = match (refusal, CallbackName::new(name)) {
            (None, Ok(name)) => {
                it.questions.push(request);
                events.push(UiEvent::Callback {
                    page: PageId::new(page),
                    seq: request,
                    name,
                    payload: Payload::new(body),
                });
                return Ok(());
            }
            (refusal, _) => refusal.unwrap_or(CallbackError::UnknownCallback),
        };
        // Short, so it cannot be refused.
        let answer = reply(0, Err(refusal));
        let _ = self.tell(ToHelper::Reply { page, request }, &answer);
        Ok(())
    }
}

impl UiBackend for CefBackend {
    fn start(&mut self, config: &UiConfig, _install: Option<&CefInstallInfo>) -> Result<()> {
        // The launcher checks the bundle itself, on its thread: it reads 300 MB.
        if self.is_over {
            return Err(Error::Backend("the UI was shut down".to_owned()));
        }
        // A helper whose host page crashed goes first.
        self.helper = None;
        self.forget();
        self.max_fps = config.max_fps;
        self.max_message_bytes = config.max_message_bytes.min(MAX_BODY);

        let (to, outgoing) = mpsc::sync_channel(QUEUE);
        let (incoming, from) = mpsc::sync_channel(QUEUE);
        let started = self.clock.monotonic_us();
        let helper = Helper {
            process: Arc::new(Mutex::new(Process::Starting)),
            to: to.clone(),
            from,
            heard: Arc::new(AtomicI64::new(started.0)),
            started,
            is_loaded: false,
        };
        let talk = Talk {
            process: helper.process.clone(),
            heard: helper.heard.clone(),
            clock: self.clock.clone(),
            files: self.files.clone(),
            packages: self.packages.clone(),
            to,
            incoming,
            most_body: self.max_message_bytes,
            adapter: self.adapter,
            log_severity: log_severity(LevelFilter::current()),
            max_fps: self.max_fps,
        };
        let launcher = self.launcher.clone();
        std::thread::Builder::new()
            .name("sixm-ui-helper".to_owned())
            .spawn(move || talk.run(&*launcher, outgoing))
            .map_err(|error| Error::Backend(error.to_string()))?;
        self.helper = Some(helper);
        if let Some((size, scale)) = self.viewport {
            self.resize(size, scale)?;
        }
        Ok(())
    }

    fn create_page(&mut self, page: PageId, descriptor: &PageDescriptor) -> Result<()> {
        let id = page.get();
        let mut files = descriptor.files.clone();
        files.push(descriptor.page.clone());
        let package = Package {
            resource: descriptor.resource.clone(),
            files,
        };
        // Before the helper hears of the page: it asks for the file at once.
        lock(&self.packages).insert(id, package);
        self.pages.insert(
            id,
            Page {
                questions: Vec::new(),
            },
        );
        let create = ToHelper::Create {
            page: id,
            resource: descriptor.resource.clone(),
            path: descriptor.page.clone(),
            dev: descriptor.dev,
        };
        let told = self.tell(create, &[]);
        if told.is_err() {
            lock(&self.packages).remove(&id);
            self.pages.remove(&id);
        }
        told
    }

    fn destroy_page(&mut self, page: PageId) -> Result<()> {
        let id = page.get();
        lock(&self.packages).remove(&id);
        self.shown.remove(&id);
        if self.focused == Some(id) {
            self.focused = None;
        }
        if self.pages.remove(&id).is_some() {
            self.tell(ToHelper::Destroy { page: id }, &[])?;
        }
        Ok(())
    }

    fn set_visible(&mut self, page: PageId, visible: bool, rect: CssRect, z: u8) -> Result<()> {
        let show = ToHelper::Show {
            page: page.get(),
            visible,
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: rect.height,
            z,
        };
        let is_first = visible && self.shown.is_empty();
        if visible {
            self.shown.insert(page.get());
        } else {
            self.shown.remove(&page.get());
        }
        self.changes = self.changes.wrapping_add(1);
        // What was painted while nothing was shown is not what is shown now.
        if is_first {
            self.stale_before = self.changes;
        }
        self.tell(show, &[])
    }

    fn send_message(&mut self, page: PageId, payload: &[u8]) -> Result<u32> {
        self.tell(ToHelper::Send { page: page.get() }, payload)?;
        self.sent = self.sent.wrapping_add(1);
        Ok(self.sent)
    }

    fn reply(&mut self, page: PageId, seq: u32, body: &[u8]) -> Result<()> {
        let id = page.get();
        if !self.pages.contains_key(&id) {
            return Ok(());
        }
        let answer = ToHelper::Reply {
            page: id,
            request: seq,
        };
        // Refused, the question stays open for another answer.
        self.tell(answer, body)?;
        if let Some(it) = self.pages.get_mut(&id) {
            it.questions.retain(|it| *it != seq);
        }
        Ok(())
    }

    fn set_focus(&mut self, page: Option<PageId>) -> Result<()> {
        let page = page
            .map(PageId::get)
            .filter(|it| self.pages.contains_key(it));
        self.focused = page;
        let page = page.unwrap_or(0);
        self.tell(ToHelper::Focus { page }, &[])
    }

    fn send_input(&mut self, page: PageId, input: UiInput) -> Result<()> {
        let page = page.get();
        // A page gets no input that it did not ask for (ui.md §7).
        if self.focused != Some(page) {
            return Ok(());
        }
        let bytes = wire::frame(&ToHelper::Input { page, input }, &[])
            .map_err(|error| Error::Backend(error.to_string()))?;
        if let Some(helper) = &self.helper {
            // shortcut: a full queue loses the input and keeps the helper, which the game may flood
            // with the mouse. A key that goes up may be among it; merge moves if that is ever seen.
            let _ = helper.to.try_send(Outgoing {
                bytes,
                is_piece: false,
            });
        }
        Ok(())
    }

    fn release_texture(&mut self, token: TextureToken) -> Result<()> {
        let Some(it) = self.textures.get_mut(&token.get()) else {
            return Ok(());
        };
        it.out = false;
        if !it.live {
            // Gone for good, and no frame has it: the handle is closed.
            self.textures.remove(&token.get());
            return Ok(());
        }
        let texture = it.number;
        self.tell(ToHelper::Release { texture }, &[])
    }

    fn set_frame_rate(&mut self, fps: u32) -> Result<()> {
        self.max_fps = fps;
        self.tell(ToHelper::FrameRate { fps }, &[])
    }

    fn resize(&mut self, viewport: CssSize, scale: f32) -> Result<()> {
        self.viewport = Some((viewport, scale));
        let resize = ToHelper::Resize {
            width: viewport.width,
            height: viewport.height,
            scale,
        };
        self.changes = self.changes.wrapping_add(1);
        self.stale_before = self.changes;
        self.tell(resize, &[])
    }

    fn drain_events(&mut self, out: &mut Vec<UiEvent>) -> Result<usize> {
        let before = out.len();
        // No more than one queue full in a frame.
        let mut taken_now = 0;
        while taken_now < QUEUE {
            let Some(Ok(incoming)) = self.helper.as_ref().map(|it| it.from.try_recv()) else {
                break;
            };
            taken_now += 1;
            let taken = match incoming {
                Incoming::Said(said, body) => self.take(said, body, out).map_err(str::to_owned),
                Incoming::Gone(why) => Err(why),
            };
            if let Err(why) = taken {
                self.end(&why, out);
            }
        }
        if let Some(helper) = &self.helper {
            let now = self.clock.monotonic_us().0;
            let late = if !helper.is_loaded && now - helper.started.0 >= START_US {
                // No helper is started before the adapter is known.
                Some(match (self.adapter)() {
                    Some(_) => "it did not start in time",
                    None => "the game's graphics adapter is unknown",
                })
            } else if helper.is_loaded
                // After a long frame of the game the queue is full, and the reader could not read.
                && taken_now < QUEUE
                && now - helper.heard.load(Ordering::Relaxed) >= SILENCE_US
            {
                Some("it does not answer")
            } else {
                None
            };
            if let Some(why) = self.broken.or(late) {
                self.end(why, out);
            }
        }
        Ok(out.len() - before)
    }

    /// Ends the helper: what a browser holds is freed with its process.
    fn drain(&mut self) -> Result<()> {
        self.helper = None;
        self.forget();
        Ok(())
    }

    fn shutdown(&mut self) -> Result<()> {
        self.is_over = true;
        self.drain()
    }
}

/// What the threads of one helper share.
struct Talk {
    process: Arc<Mutex<Process>>,
    heard: Arc<AtomicI64>,
    clock: Arc<dyn Clock>,
    files: Arc<dyn Files>,
    packages: Packages,
    to: SyncSender<Outgoing>,
    incoming: SyncSender<Incoming>,
    /// The longest message of a page.
    most_body: usize,
    /// What the first frame says, once the adapter is known.
    adapter: GameAdapter,
    log_severity: u8,
    max_fps: u32,
}

impl Talk {
    /// Starts the helper, writes to it on a second thread and reads from it on this one.
    fn run(self, launcher: &dyn Launch, outgoing: Receiver<Outgoing>) {
        let why = match self.converse(launcher, outgoing) {
            Ok(never) => match never {},
            Err(error) => error.to_string(),
        };
        // Nobody listens any more once the backend has ended it.
        let _ = self.incoming.send(Incoming::Gone(why));
    }

    fn converse(
        &self,
        launcher: &dyn Launch,
        outgoing: Receiver<Outgoing>,
    ) -> io::Result<std::convert::Infallible> {
        let adapter = loop {
            if let Some(adapter) = (self.adapter)() {
                break adapter;
            }
            if matches!(*lock(&self.process), Process::Ended) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            std::thread::sleep(ADAPTER_EVERY);
        };
        let Connection {
            mut from_helper,
            mut to_helper,
            process,
        } = launcher.launch()?;
        {
            let mut slot = lock(&self.process);
            // It was ended while it started: `process` goes, and the helper with it.
            if matches!(*slot, Process::Ended) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            *slot = Process::Runs { process };
        }
        let start = ToHelper::Start {
            protocol: PROTOCOL,
            log_severity: self.log_severity,
            max_fps: self.max_fps,
            adapter,
        };
        // Before the writer: nothing of the game comes first.
        wire::write(&mut to_helper, &start, &[])?;
        // One token in it for each piece of a file that waits.
        let (room, written) = mpsc::sync_channel::<()>(FILE_PIECES);
        let gone = self.incoming.clone();
        std::thread::Builder::new()
            .name("sixm-ui-helper-write".to_owned())
            .spawn(move || {
                // Ends with the helper, or when the backend drops it and every sender is gone.
                while let Ok(frame) = outgoing.recv() {
                    let written_out = to_helper
                        .write_all(&frame.bytes)
                        .and_then(|()| to_helper.flush());
                    // Without a writer nothing of the game arrives: the helper has to end.
                    if let Err(error) = written_out {
                        let why = format!("it cannot be written to: {error}");
                        let _ = gone.send(Incoming::Gone(why));
                        break;
                    }
                    if frame.is_piece {
                        let _ = written.try_recv();
                    }
                }
            })?;

        let protocol = match wire::read(&mut from_helper)? {
            (FromHelper::Hello { protocol }, _) => Some(protocol),
            _ => None,
        };
        if protocol != Some(PROTOCOL) {
            if let Some(found) = protocol {
                launcher.wrong_protocol(found);
            }
            return Err(io::Error::other(
                "it speaks another version of the protocol",
            ));
        }
        let mut lines = Lines::default();
        loop {
            let (said, mut body) = wire::read(&mut from_helper)?;
            // What waits for the game is bounded: only a question has a body, and of one that is too
            // long only as much is kept as shows that it is.
            if !matches!(said, FromHelper::Callback { .. }) && !body.is_empty() {
                return Err(io::Error::other("it sends what nothing takes"));
            }
            if body.len() > self.most_body {
                body.truncate(self.most_body + 1);
                body.shrink_to_fit();
            }
            let now = self.clock.monotonic_us().0;
            self.heard.store(now, Ordering::Relaxed);
            match said {
                FromHelper::Alive => {}
                FromHelper::Log { text } => lines.write(&text, now),
                FromHelper::File {
                    request,
                    page,
                    path,
                } => self.serve(request, page, &path, &room)?,
                said => {
                    if self.incoming.send(Incoming::Said(said, body)).is_err() {
                        return Err(io::ErrorKind::Interrupted.into());
                    }
                }
            }
        }
    }

    /// Answers with a file of the package of `page`, if the page declares it. The helper has its own
    /// look at the path; this one is what counts.
    fn serve(&self, request: u32, page: u32, path: &str, room: &SyncSender<()>) -> io::Result<()> {
        if path.len() > MOST_TEXT {
            return Err(io::Error::other("it asks for a path that is too long"));
        }
        let resource = {
            let packages = lock(&self.packages);
            let package = packages.get(&page);
            let declared = package.filter(|it| it.files.iter().any(|file| file == path));
            declared.map(|it| it.resource.clone())
        };
        let file = resource.and_then(|it| self.files.read(&it, path));
        let found = file.is_some();
        let file = file.unwrap_or_default();
        let mut pieces = file.chunks(MAX_BODY).peekable();
        loop {
            let piece = pieces.next().unwrap_or_default();
            let more = pieces.peek().is_some();
            let header = ToHelper::File {
                request,
                found,
                more,
            };
            let frame = Outgoing {
                bytes: wire::frame(&header, piece)?,
                is_piece: true,
            };
            // The reader may wait: it is no thread of the game.
            if room.send(()).is_err() || self.to.send(frame).is_err() {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            // Nothing of the helper is read meanwhile; that it takes the pieces says it lives.
            let now = self.clock.monotonic_us().0;
            self.heard.store(now, Ordering::Relaxed);
            if !more {
                return Ok(());
            }
        }
    }
}

/// The words of a helper, cut to what a log line may take.
fn clipped(text: &str) -> &str {
    &text[..text.floor_char_boundary(MOST_TEXT)]
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::{LINES_PER_SEC, Lines};

    #[test]
    fn a_page_writes_so_many_lines_in_a_second() {
        let mut lines = Lines::default();
        assert_eq!(lines.begin(5_000_000), None);
        let taken = (0..LINES_PER_SEC + 3).filter(|_| lines.take()).count();
        assert_eq!(taken as u32, LINES_PER_SEC);
        assert_eq!(lines.begin(5_999_999), None);
        assert_eq!(lines.begin(6_000_000), Some(3));
        assert!(lines.take());
        assert_eq!(lines.begin(7_000_000), None);
    }
}
