//! Which script thread of the game has the ticks (game-adapter.md §10.1). Always the same one: many
//! flags of a character belong to the script thread that set them, and only that one can clear them.

/// The numbers of the election, from the build data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ElectionConfig {
    /// Frames an election takes.
    pub elect_frames: u64,
    /// Frames without the elected thread until the next election.
    pub lost_frames: u64,
}

/// A thread that was seen during the election.
#[derive(Debug)]
struct Candidate {
    thread: i64,
    frames: u64,
    last: i64,
}

#[derive(Debug)]
enum Stage {
    Electing { began: Option<i64> },
    Elected { thread: i64, seen: i64 },
}

#[derive(Debug)]
pub(super) struct Election {
    config: ElectionConfig,
    stage: Stage,
    candidates: Vec<Candidate>,
}

impl Election {
    pub(super) fn new(config: ElectionConfig) -> Self {
        Self {
            config,
            stage: Stage::Electing { began: None },
            candidates: Vec::with_capacity(64),
        }
    }

    /// The elected thread, if there is one.
    pub(super) fn chosen(&self) -> Option<i64> {
        match self.stage {
            Stage::Elected { thread, .. } => Some(thread),
            Stage::Electing { .. } => None,
        }
    }

    /// Whether the thread that runs in `frame` is the elected one. Counts it if there is none.
    pub(super) fn is_elected(&mut self, frame: i64, thread: i64) -> bool {
        if let Stage::Elected {
            thread: chosen,
            seen,
        } = &mut self.stage
        {
            if *chosen == thread {
                *seen = frame;
                return true;
            }
            // A counter that starts again counts as a loss: the scripts did too.
            if frame.abs_diff(*seen) < self.config.lost_frames {
                return false;
            }
            tracing::info!(
                thread = *chosen,
                frame,
                "script thread lost: electing another"
            );
            self.stage = Stage::Electing { began: None };
        }
        self.elect(frame, thread)
    }

    fn elect(&mut self, frame: i64, thread: i64) -> bool {
        let Stage::Electing { began } = &mut self.stage else {
            return false;
        };
        let began = *began.get_or_insert_with(|| {
            self.candidates.clear();
            frame
        });
        // What is not a thread of a script cannot be elected.
        if thread > 0 {
            match self.candidates.iter_mut().find(|it| it.thread == thread) {
                None => self.candidates.push(Candidate {
                    thread,
                    frames: 1,
                    last: frame,
                }),
                Some(known) if known.last != frame => {
                    known.frames += 1;
                    known.last = frame;
                }
                Some(_) => {}
            }
        }
        let took = frame.abs_diff(began);
        if took < self.config.elect_frames {
            return false;
        }
        // Most frames wins, and the lowest number among equals.
        let best = self.candidates.iter();
        let best = best.max_by_key(|it| (it.frames, -it.thread));
        let Some(&Candidate {
            thread: chosen,
            frames,
            ..
        }) = best
        else {
            return false;
        };
        let threads = self.candidates.len();
        tracing::info!(
            thread = chosen,
            frames,
            took,
            threads,
            "script thread elected"
        );
        self.stage = Stage::Elected {
            thread: chosen,
            seen: frame,
        };
        chosen == thread
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn election() -> Election {
        Election::new(ElectionConfig {
            elect_frames: 60,
            lost_frames: 90,
        })
    }

    /// Runs `threads` in each of `frames`, and returns the first frame that had a tick.
    fn run(
        election: &mut Election,
        frames: std::ops::Range<i64>,
        threads: impl Fn(i64) -> Vec<i64>,
    ) -> Option<(i64, i64)> {
        frames
            .flat_map(|frame| threads(frame).into_iter().map(move |it| (frame, it)))
            .find(|(frame, thread)| election.is_elected(*frame, *thread))
    }

    #[test]
    fn elects_after_60_frames() {
        let mut election = election();
        assert_eq!(run(&mut election, 100..160, |_| vec![7]), None);
        assert_eq!(election.chosen(), None);
        assert!(election.is_elected(160, 7));
        assert_eq!(election.chosen(), Some(7));
    }

    #[test]
    fn most_frames_wins() {
        let mut election = election();
        // 3 calls ten times in every second frame, and 9 once in every frame.
        let threads = |frame| match frame % 2 {
            0 => [vec![3; 10], vec![9]].concat(),
            _ => vec![9],
        };
        let _ = run(&mut election, 0..61, threads);
        assert_eq!(election.chosen(), Some(9));
        assert!(!election.is_elected(61, 3));
    }

    #[test]
    fn tie_goes_to_the_lowest_thread_id() {
        let mut election = election();
        let _ = run(&mut election, 0..60, |_| vec![9, 4, 6]);
        // All have 60 frames, and the one that calls next has no advantage from it.
        assert!(!election.is_elected(60, 0));
        assert_eq!(election.chosen(), Some(4));
    }

    #[test]
    fn re_elects_after_90_lost_frames() {
        let mut election = election();
        let _ = run(&mut election, 0..61, |_| vec![4, 9]);
        assert_eq!(election.chosen(), Some(4));
        assert_eq!(run(&mut election, 61..150, |_| vec![9]), None);
        assert_eq!(election.chosen(), Some(4), "89 frames are not a loss");
        let ticked = run(&mut election, 150..300, |_| vec![9]);
        assert_eq!(ticked, Some((210, 9)));
    }

    #[test]
    fn thread_id_at_or_below_zero_is_never_elected() {
        let mut election = election();
        assert_eq!(run(&mut election, 0..200, |_| vec![0, -1]), None);
        assert_eq!(run(&mut election, 200..300, |_| vec![0, 5]), Some((200, 5)));
    }

    /// Loading a save may start the frames of the game again. That may not end the ticks for as long
    /// as the last session was.
    #[test]
    fn a_frame_counter_that_starts_again_leads_to_an_election() {
        let mut election = election();
        let _ = run(&mut election, 10_000..10_061, |_| vec![4]);
        assert_eq!(run(&mut election, 0..200, |_| vec![9]), Some((60, 9)));
    }
}
