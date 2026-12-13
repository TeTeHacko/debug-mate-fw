//! The confirm-after-health-check logic of a freshly updated firmware.
use dm_core::health::{ALL, DEADLINE_MS, Health, Missing, SAMPLER, UI, USB, Verdict};

#[test]
fn all_flags_in_time_confirm_once() {
    let mut h = Health::new(true, 1000);
    assert!(h.unconfirmed());
    h.set(UI);
    h.set(USB);
    assert_eq!(h.poll(2000), Verdict::Wait);
    h.set(SAMPLER);
    h.set(SAMPLER); // twice is harmless
    assert_eq!(h.poll(3000), Verdict::Confirm);
    assert!(!h.unconfirmed());
    assert_eq!(h.poll(3001), Verdict::Wait, "once");
    assert_eq!(
        h.poll(1000 + DEADLINE_MS + 1),
        Verdict::Wait,
        "no late restart"
    );
}

#[test]
fn a_missing_flag_at_the_deadline_restarts_and_names_it() {
    let mut h = Health::new(true, 0);
    h.set(UI);
    h.set(USB);
    assert_eq!(h.poll(DEADLINE_MS - 1), Verdict::Wait);
    let v = h.poll(DEADLINE_MS);
    assert_eq!(v, Verdict::Restart(Missing(SAMPLER)));
    assert_eq!(format!("{}", Missing(SAMPLER)), "SAMPLER");
    assert_eq!(format!("{}", Missing(UI | USB)), "UI USB");
    assert_eq!(h.poll(DEADLINE_MS + 1), Verdict::Wait, "once");
    // still the unconfirmed new image until the restart: a host polling in between must not read
    // "confirmed" (found on HW: dmctl reported a rolled-back image as confirmed)
    assert!(h.unconfirmed());

    let mut h = Health::new(true, 0);
    assert_eq!(h.poll(DEADLINE_MS), Verdict::Restart(Missing(ALL)));
}

#[test]
fn the_clock_wrapping_is_a_difference() {
    let boot = u32::MAX - 1000;
    let mut h = Health::new(true, boot);
    assert_eq!(h.poll(boot.wrapping_add(DEADLINE_MS - 1)), Verdict::Wait);
    assert_eq!(
        h.poll(boot.wrapping_add(DEADLINE_MS)),
        Verdict::Restart(Missing(ALL))
    );
}

#[test]
fn a_valid_image_never_acts() {
    let mut h = Health::new(false, 0);
    assert!(!h.unconfirmed());
    assert_eq!(h.poll(DEADLINE_MS * 2), Verdict::Wait);
    h.set(ALL);
    assert_eq!(h.poll(1), Verdict::Wait);
}

#[test]
fn unknown_until_read_counts_as_unconfirmed() {
    // the firmware starts pending (unknown) until otadata was read: a host polling right after
    // boot must not take an image that is still to be checked for confirmed
    let mut h = Health::new(true, 0);
    assert!(h.unconfirmed());
    h.set_pending(false);
    assert!(!h.unconfirmed());
    assert_eq!(h.poll(DEADLINE_MS), Verdict::Wait);
}
