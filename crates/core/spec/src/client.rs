//! The client of a test: the one of the game, over the fake game and a page nobody draws.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::Value;
use sixm_client_core::ClientScripts;
use sixm_game_api::fake::FakeGame;
use sixm_game_api::{ModelKey, Vec3};
use sixm_proto::ControlMessage;
use sixm_resources::ConvarSet;
use sixm_scripting::LuaHost;
use sixm_scripting::api::Scalar;
use sixm_scripting::test::{Answer, Mock, Said};
use sixm_ui::{
    CefInstallInfo, CssRect, CssSize, MockBackend, PageDescriptor, PageId, RecordedCall, UiBackend,
    UiConfig, UiEvent,
};

use crate::clock::SkippingClock;
use crate::run::{World, budget};

/// The ped of the player.
const MODEL: ModelKey = ModelKey(1);

/// The picture of a player.
const AREA: CssRect = CssRect::new(0.0, 0.0, 1920.0, 1080.0);

/// Where the pages go, for this side to look at.
#[derive(Clone, Default)]
struct Notes(Arc<Mutex<MockBackend>>);

impl Notes {
    fn mock(&self) -> MutexGuard<'_, MockBackend> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl UiBackend for Notes {
    fn start(&mut self, cfg: &UiConfig, install: Option<&CefInstallInfo>) -> sixm_ui::Result<()> {
        self.mock().start(cfg, install)
    }

    fn create_page(&mut self, page: PageId, descriptor: &PageDescriptor) -> sixm_ui::Result<()> {
        self.mock().create_page(page, descriptor)
    }

    fn destroy_page(&mut self, page: PageId) -> sixm_ui::Result<()> {
        self.mock().destroy_page(page)
    }

    fn set_visible(
        &mut self,
        page: PageId,
        visible: bool,
        rect: CssRect,
        z: u8,
    ) -> sixm_ui::Result<()> {
        self.mock().set_visible(page, visible, rect, z)
    }

    fn send_message(&mut self, page: PageId, payload: &[u8]) -> sixm_ui::Result<u32> {
        self.mock().send_message(page, payload)
    }

    fn reply(&mut self, page: PageId, seq: u32, body: &[u8]) -> sixm_ui::Result<()> {
        self.mock().reply(page, seq, body)
    }

    fn set_frame_rate(&mut self, fps: u32) -> sixm_ui::Result<()> {
        self.mock().set_frame_rate(fps)
    }

    fn resize(&mut self, viewport: CssSize, scale: f32) -> sixm_ui::Result<()> {
        self.mock().resize(viewport, scale)
    }

    fn drain_events(&mut self, out: &mut Vec<UiEvent>) -> sixm_ui::Result<usize> {
        self.mock().drain_events(out)
    }

    fn drain(&mut self) -> sixm_ui::Result<()> {
        self.mock().drain()
    }

    fn shutdown(&mut self) -> sixm_ui::Result<()> {
        self.mock().shutdown()
    }
}

pub struct Client {
    game: Arc<FakeGame>,
    scripts: ClientScripts,
    notes: Notes,
    /// The replies nobody took yet.
    replies: Vec<(u32, Answer)>,
}

impl Client {
    pub fn new(clock: &Arc<SkippingClock>) -> Self {
        let game = FakeGame::new(Arc::clone(clock) as _, MODEL, Vec3::default());
        let game = Arc::new(game);
        let mut scripts =
            ClientScripts::new(budget(), Arc::clone(clock) as _, Arc::clone(&game) as _);
        let notes = Notes::default();
        scripts.show_pages_with(Box::new(notes.clone()), &UiConfig::default(), None, AREA);
        Self {
            game,
            scripts,
            notes,
            replies: Vec::new(),
        }
    }
}

/// What a page reads of the body of a response.
fn read(body: &[u8]) -> Answer {
    let mut body: Value = serde_json::from_slice(body).map_err(|error| error.to_string())?;
    if body["ok"] != true {
        let code = body["error"]["code"].as_str();
        return Err(code.unwrap_or("invalid_payload").to_owned());
    }
    Ok(Scalar::from_json(body["payload"].take()))
}

impl World for Client {
    const TICKS_PER_SECOND: i64 = 60;

    fn host(&mut self) -> &mut LuaHost {
        self.scripts.host()
    }

    fn tick(&mut self) {
        self.game.advance();
        self.scripts.tick(None);
        self.scripts.host().take_outgoing();
        let mut mock = self.notes.mock();
        let replies = mock.calls().iter().filter_map(|call| match call {
            RecordedCall::Reply { seq, body, .. } => Some((*seq, read(body))),
            _ => None,
        });
        self.replies.extend(replies);
        mock.clear_calls();
    }

    /// A client only has the replicated ones.
    fn set_convar(&mut self, name: &str, value: &str) -> Result<(), String> {
        // The client leaves a bad one out with a word in the log, and a test has to hear of it.
        let checked = ConvarSet::default().set(name, value, true, None);
        checked.map_err(|error| error.to_string())?;
        let (name, value) = (name.to_owned(), Some(value.to_owned()));
        self.scripts.hear(&ControlMessage::Convar { name, value });
        Ok(())
    }

    fn ask_for_page(&mut self, resource: &str, mock: &Mock) -> Option<Result<u32, String>> {
        let body = match &mock.said {
            Said::Body(body) => body.clone(),
            Said::Fields(fields) => fields.to_json().to_string().into_bytes(),
            // `set_convar` takes those.
            Said::Convar(_) => return None,
        };
        let host = format!("{resource}.sixm");
        let asked = self.scripts.page_request(&host, &mock.name, &body);
        let asked = asked.map(|(_, seq)| seq);
        Some(asked.map_err(|error| error.code().to_owned()))
    }

    fn reply_of_page(&mut self, seq: u32) -> Option<Answer> {
        let index = self.replies.iter().position(|(it, _)| *it == seq)?;
        Some(self.replies.swap_remove(index).1)
    }
}
