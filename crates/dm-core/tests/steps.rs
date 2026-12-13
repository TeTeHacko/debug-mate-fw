//! The setup-with-undo helper and the sampler state.
use dm_core::steps::{SamplerState, run};

/// Fake resources: step `k` takes slot `k`; `fail_at` makes one step fail. Records the order.
struct Fake {
    held: [bool; 5],
    log: Vec<(char, usize)>,
}

impl Fake {
    fn run(&mut self, fail_at: Option<usize>) -> Result<(), (usize, &'static str)> {
        let held = std::cell::RefCell::new(&mut self.held);
        let log = std::cell::RefCell::new(&mut self.log);
        run(
            5,
            |k| {
                if Some(k) == fail_at {
                    return Err("no memory");
                }
                held.borrow_mut()[k] = true;
                log.borrow_mut().push(('+', k));
                Ok(())
            },
            |k| {
                held.borrow_mut()[k] = false;
                log.borrow_mut().push(('-', k));
            },
        )
    }
}

#[test]
fn each_step_failing_undoes_exactly_the_earlier_ones_newest_first() {
    for k in 0..5 {
        let mut f = Fake {
            held: [false; 5],
            log: vec![],
        };
        assert_eq!(f.run(Some(k)), Err((k, "no memory")));
        assert_eq!(f.held, [false; 5], "step {k}: nothing stays held");
        let undone: Vec<usize> = f.log.iter().filter(|e| e.0 == '-').map(|e| e.1).collect();
        assert_eq!(
            undone,
            (0..k).rev().collect::<Vec<_>>(),
            "step {k}: reverse order, only the acquired"
        );
        // a following run succeeds and holds everything
        f.log.clear();
        assert_eq!(f.run(None), Ok(()));
        assert_eq!(f.held, [true; 5]);
        assert!(f.log.iter().all(|e| e.0 == '+'), "no undo on success");
    }
}

#[test]
fn state_wire_values() {
    assert_eq!(SamplerState::default(), SamplerState::Stopped);
    for s in [
        SamplerState::Stopped,
        SamplerState::Running,
        SamplerState::Failed,
    ] {
        assert_eq!(SamplerState::from_u8(s as u8), s);
    }
    assert_eq!(SamplerState::from_u8(77), SamplerState::Failed);
}
