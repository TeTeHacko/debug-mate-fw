//! Menu selector and the sequence driver that ties the patterns together.
//!
//! [`Selector`] is the host-independent menu model (the pattern entries followed by an exit
//! entry). [`Panel`] combines it with the active pattern, best-tally table, the end-of-run
//! overlay and the host's pause overlay (Resume / Quit), and renders everything into a
//! [`Canvas`].

use crate::Input;
use crate::frames::{BLACK, BLUE, CORNER_RADIUS, Canvas, GREEN, GREY, WHITE, YELLOW};
use crate::patterns::{
    Blocks, Bricks, Descent, Glide, PATTERN_COUNT, PatternId, Rally, Rng, Swarm, Trail,
};
use crate::strings;

/// One entry of the menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    /// Starts the pattern with this identifier.
    Pattern(PatternId),
    /// Leaves the sequence; the host closes its view.
    Exit,
}

/// The menu model: a wrap-around selection over all patterns and the exit entry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selector {
    selected: usize,
}

impl Selector {
    /// A selector on the first entry.
    #[must_use]
    pub const fn new() -> Self {
        Self { selected: 0 }
    }

    /// Number of entries (the patterns plus exit).
    #[must_use]
    pub const fn entry_count(&self) -> usize {
        PATTERN_COUNT + 1
    }

    /// Index of the selected entry.
    #[must_use]
    pub const fn selected(&self) -> usize {
        self.selected
    }

    /// The selected entry.
    #[must_use]
    pub fn entry(&self) -> Entry {
        match PatternId::from_index(self.selected) {
            Some(id) => Entry::Pattern(id),
            None => Entry::Exit,
        }
    }

    /// Moves to the next entry, wrapping.
    pub fn next(&mut self) {
        self.selected = (self.selected + 1) % self.entry_count();
    }

    /// Moves to the previous entry, wrapping.
    pub fn prev(&mut self) {
        self.selected = (self.selected + self.entry_count() - 1) % self.entry_count();
    }

    /// Selects an entry by index (no-op when out of range).
    pub fn select(&mut self, index: usize) {
        if index < self.entry_count() {
            self.selected = index;
        }
    }
}

#[allow(clippy::large_enum_variant)]
enum Active {
    Blocks(Blocks),
    Rally(Rally),
    Trail(Trail),
    Bricks(Bricks),
    Swarm(Swarm),
    Descent(Descent),
    Glide(Glide),
}

impl Active {
    fn id(&self) -> PatternId {
        match self {
            Self::Blocks(_) => PatternId::Blocks,
            Self::Rally(_) => PatternId::Rally,
            Self::Trail(_) => PatternId::Trail,
            Self::Bricks(_) => PatternId::Bricks,
            Self::Swarm(_) => PatternId::Swarm,
            Self::Descent(_) => PatternId::Descent,
            Self::Glide(_) => PatternId::Glide,
        }
    }

    fn input(&mut self, input: Input) {
        match self {
            Self::Blocks(s) => s.input(input),
            Self::Rally(s) => s.input(input),
            Self::Trail(s) => s.input(input),
            Self::Bricks(s) => s.input(input),
            Self::Swarm(s) => s.input(input),
            Self::Descent(s) => s.input(input),
            Self::Glide(s) => s.input(input),
        }
    }

    fn tick(&mut self, dt_ms: u32) {
        match self {
            Self::Blocks(s) => s.tick(dt_ms),
            Self::Rally(s) => s.tick(dt_ms),
            Self::Trail(s) => s.tick(dt_ms),
            Self::Bricks(s) => s.tick(dt_ms),
            Self::Swarm(s) => s.tick(dt_ms),
            Self::Descent(s) => s.tick(dt_ms),
            Self::Glide(s) => s.tick(dt_ms),
        }
    }

    fn draw(&self, canvas: &mut Canvas, best: u32) {
        match self {
            Self::Blocks(s) => s.draw(canvas, best),
            Self::Rally(s) => s.draw(canvas, best),
            Self::Trail(s) => s.draw(canvas, best),
            Self::Bricks(s) => s.draw(canvas, best),
            Self::Swarm(s) => s.draw(canvas, best),
            Self::Descent(s) => s.draw(canvas, best),
            Self::Glide(s) => s.draw(canvas, best),
        }
    }

    fn tally(&self) -> u32 {
        match self {
            Self::Blocks(s) => s.tally(),
            Self::Rally(s) => s.tally(),
            Self::Trail(s) => s.tally(),
            Self::Bricks(s) => s.tally(),
            Self::Swarm(s) => s.tally(),
            Self::Descent(s) => s.tally(),
            Self::Glide(s) => s.tally(),
        }
    }

    fn over(&self) -> bool {
        match self {
            Self::Blocks(s) => s.over(),
            Self::Rally(s) => s.over(),
            Self::Trail(s) => s.over(),
            Self::Bricks(s) => s.over(),
            Self::Swarm(s) => s.over(),
            Self::Descent(s) => s.over(),
            Self::Glide(s) => s.over(),
        }
    }
}

const OVER_MS: u32 = 2500;
/// Longest time step a single tick may advance (a host that stalled does not fast-forward).
const MAX_TICK_MS: u32 = 500;

/// The pause overlay's entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PauseEntry {
    Resume,
    Quit,
}

/// The pattern sequence driver.
pub struct Panel {
    selector: Selector,
    rng: Rng,
    active: Option<Active>,
    best: [u32; PATTERN_COUNT],
    over: bool,
    over_ms: u32,
    done: bool,
    pause: Option<PauseEntry>,
    corner_radius: i32,
}

impl Panel {
    /// Starts the sequence at the menu with the given RNG seed.
    #[must_use]
    pub const fn new(seed: u32) -> Self {
        Self {
            selector: Selector::new(),
            rng: Rng::new(seed),
            active: None,
            best: [0; PATTERN_COUNT],
            over: false,
            over_ms: 0,
            done: false,
            pause: None,
            corner_radius: CORNER_RADIUS,
        }
    }

    /// Sets the radius of the rounded corners [`Panel::render`] blacks out (0 = none).
    pub fn set_corner_radius(&mut self, radius: i32) {
        self.corner_radius = radius.max(0);
    }

    /// Goes back from the menu or pauses the running sequence.
    pub fn back(&mut self) {
        if self.active.is_some() {
            self.pause();
        } else {
            self.finish();
        }
    }

    /// Opens the pause overlay (the host's long press): time stops, the wheel picks Resume or
    /// Quit and a short press confirms; Quit finishes the sequence ([`Panel::done`]). A second
    /// call while paused resumes.
    pub fn pause(&mut self) {
        if self.done {
            return;
        }
        self.pause = match self.pause {
            None => Some(PauseEntry::Resume),
            Some(_) => None,
        };
    }

    /// Whether the pause overlay is open.
    #[must_use]
    pub const fn paused(&self) -> bool {
        self.pause.is_some()
    }

    /// Finishes the sequence (the host closes its view).
    pub fn finish(&mut self) {
        self.done = true;
        self.pause = None;
    }

    /// The menu selector.
    #[must_use]
    pub const fn selector(&self) -> &Selector {
        &self.selector
    }

    /// The active pattern, if one is running (or its end overlay is showing).
    #[must_use]
    pub fn active(&self) -> Option<PatternId> {
        self.active.as_ref().map(Active::id)
    }

    /// Tally of the active pattern.
    #[must_use]
    pub fn tally(&self) -> u32 {
        self.active.as_ref().map_or(0, Active::tally)
    }

    /// Best tally recorded in this sequence for `id`.
    #[must_use]
    pub fn best(&self, id: PatternId) -> u32 {
        self.best[id.index()]
    }

    /// Whether the exit entry was chosen or the host asked to finish.
    #[must_use]
    pub const fn done(&self) -> bool {
        self.done
    }

    /// Whether the active pattern has ended and its overlay is showing.
    #[must_use]
    pub const fn over(&self) -> bool {
        self.over
    }

    /// Applies an input event.
    pub fn input(&mut self, input: Input) {
        if self.done {
            return;
        }
        if let Some(entry) = self.pause {
            match input {
                Input::WheelLeft | Input::WheelRight => {
                    self.pause = Some(match entry {
                        PauseEntry::Resume => PauseEntry::Quit,
                        PauseEntry::Quit => PauseEntry::Resume,
                    });
                }
                Input::ShortPress => match entry {
                    PauseEntry::Resume => self.pause = None,
                    PauseEntry::Quit => self.finish(),
                },
                Input::Tick(_) => {}
            }
            return;
        }
        if self.active.is_some() {
            self.input_active(input);
            return;
        }
        match input {
            Input::WheelLeft => self.selector.prev(),
            Input::WheelRight => self.selector.next(),
            Input::ShortPress => match self.selector.entry() {
                Entry::Pattern(id) => self.start(id),
                Entry::Exit => self.done = true,
            },
            Input::Tick(_) => {}
        }
    }

    /// Renders the current screen over the canvas contents and masks the rounded corners.
    pub fn render(&self, canvas: &mut Canvas) {
        self.render_unmasked(canvas);
        canvas.mask_rounded(self.corner_radius);
    }

    fn render_unmasked(&self, canvas: &mut Canvas) {
        canvas.clear(BLACK);
        if let Some(active) = &self.active {
            let best = self.best[active.id().index()];
            active.draw(canvas, best);
            if self.over {
                draw_over(canvas, active.tally(), best);
            }
        } else if !self.done {
            self.draw_menu(canvas);
        }
        if let Some(entry) = self.pause {
            draw_pause(canvas, entry);
        }
    }

    fn start(&mut self, id: PatternId) {
        let seed = self.rng.next_u32();
        self.active = Some(match id {
            PatternId::Blocks => Active::Blocks(Blocks::new(seed)),
            PatternId::Rally => Active::Rally(Rally::new(seed)),
            PatternId::Trail => Active::Trail(Trail::new(seed)),
            PatternId::Bricks => Active::Bricks(Bricks::new(seed)),
            PatternId::Swarm => Active::Swarm(Swarm::new(seed)),
            PatternId::Descent => Active::Descent(Descent::new(seed)),
            PatternId::Glide => Active::Glide(Glide::new(seed)),
        });
        self.over = false;
        self.over_ms = 0;
    }

    fn return_to_menu(&mut self) {
        self.active = None;
        self.over = false;
        self.over_ms = 0;
    }

    fn input_active(&mut self, input: Input) {
        if self.over {
            match input {
                Input::ShortPress => self.return_to_menu(),
                Input::Tick(dt) => {
                    let dt = dt.min(MAX_TICK_MS);
                    if dt >= self.over_ms {
                        self.return_to_menu();
                    } else {
                        self.over_ms -= dt;
                    }
                }
                Input::WheelLeft | Input::WheelRight => {}
            }
            return;
        }
        let tick = match input {
            Input::Tick(dt) => Some(dt.min(MAX_TICK_MS)),
            _ => None,
        };
        let Some(active) = self.active.as_mut() else {
            return;
        };
        match tick {
            Some(dt) => active.tick(dt),
            None => active.input(input),
        }
        let id = active.id();
        let tally = active.tally();
        let over = active.over();
        if tally > self.best[id.index()] {
            self.best[id.index()] = tally;
        }
        if over {
            self.over = true;
            self.over_ms = OVER_MS;
        }
    }

    fn draw_menu(&self, canvas: &mut Canvas) {
        const ITEMS: [&[u8]; PATTERN_COUNT + 1] = [
            &strings::TXT_01,
            &strings::TXT_02,
            &strings::TXT_03,
            &strings::TXT_04,
            &strings::TXT_05,
            &strings::TXT_06,
            &strings::TXT_07,
            &strings::TXT_08,
        ];
        canvas.draw_encoded_center(14, 3, WHITE, &strings::TXT_00);
        canvas.fill_rect(40, 44, 216, 2, GREY);
        for (i, item) in ITEMS.iter().enumerate() {
            let y = 56 + i as i32 * 22;
            if i == self.selector.selected() {
                canvas.fill_rect(78, y - 2, 140, 18, BLUE);
            }
            canvas.draw_encoded_center(y, 2, WHITE, item);
        }
    }
}

fn draw_pause(canvas: &mut Canvas, entry: PauseEntry) {
    canvas.fill_rect(58, 52, 180, 136, BLACK);
    canvas.rect_outline(58, 52, 180, 136, GREY);
    canvas.draw_encoded_center(66, 3, WHITE, &strings::TXT_16);
    for (i, (label, e)) in [
        (&strings::TXT_18[..], PauseEntry::Resume),
        (&strings::TXT_08[..], PauseEntry::Quit),
    ]
    .into_iter()
    .enumerate()
    {
        let y = 110 + i as i32 * 34;
        if e == entry {
            canvas.fill_rect(88, y - 5, 120, 24, BLUE);
        }
        canvas.draw_encoded_center(y, 2, WHITE, label);
    }
}

fn draw_over(canvas: &mut Canvas, tally: u32, best: u32) {
    canvas.fill_rect(48, 65, 200, 110, BLACK);
    canvas.rect_outline(48, 65, 200, 110, GREY);
    canvas.draw_encoded_center(82, 3, WHITE, &strings::TXT_09);
    canvas.draw_encoded_u32_center(116, 2, YELLOW, &strings::TXT_10, tally);
    canvas.draw_encoded_u32_center(140, 2, GREEN, &strings::TXT_11, best);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frames::PIXELS;

    #[test]
    fn selector_wraps_over_all_entries() {
        let mut s = Selector::new();
        assert_eq!(s.entry_count(), PATTERN_COUNT + 1);
        assert_eq!(s.selected(), 0);
        assert_eq!(s.entry(), Entry::Pattern(PatternId::Blocks));
        for i in 1..=PATTERN_COUNT {
            s.next();
            assert_eq!(s.selected(), i);
        }
        assert_eq!(s.entry(), Entry::Exit);
        s.next();
        assert_eq!(s.selected(), 0);
        s.prev();
        assert_eq!(s.selected(), PATTERN_COUNT);
        assert_eq!(s.entry(), Entry::Exit);
        s.select(2);
        assert_eq!(s.selected(), 2);
        s.select(100);
        assert_eq!(s.selected(), 2);
    }

    #[test]
    fn menu_selects_pattern_and_exit() {
        let mut p = Panel::new(1);
        p.input(Input::WheelRight);
        assert_eq!(p.selector().selected(), 1);
        p.input(Input::WheelLeft);
        assert_eq!(p.selector().selected(), 0);
        p.input(Input::ShortPress);
        assert_eq!(p.active(), Some(PatternId::Blocks));
        let mut p = Panel::new(1);
        for _ in 0..PATTERN_COUNT {
            p.input(Input::WheelRight);
        }
        assert_eq!(p.selector().entry(), Entry::Exit);
        p.input(Input::ShortPress);
        assert!(p.done());
        assert_eq!(p.active(), None);
    }

    #[test]
    fn render_is_clean_when_nothing_changed_and_dirty_when_moved() {
        let mut fb = [0u8; PIXELS];
        let mut shown = [0u8; PIXELS];
        let panel = Panel::new(1);
        let dirty = {
            let mut c = Canvas::new(&mut fb, &shown).unwrap();
            panel.render(&mut c);
            c.finish()
        };
        assert!(!dirty.is_empty());
        shown.copy_from_slice(&fb);

        let dirty = {
            let mut c = Canvas::new(&mut fb, &shown).unwrap();
            panel.render(&mut c);
            c.finish()
        };
        assert!(dirty.is_empty(), "unchanged menu gives no dirty area");

        let mut moved = Panel::new(1);
        moved.input(Input::WheelRight);
        let dirty = {
            let mut c = Canvas::new(&mut fb, &shown).unwrap();
            moved.render(&mut c);
            c.finish()
        };
        assert!(!dirty.is_empty());
        for r in dirty.rects() {
            assert!(r.w > 0 && r.h > 0);
        }
    }

    #[test]
    fn back_exits_the_menu() {
        let mut p = Panel::new(7);
        p.back();
        assert!(p.done());
    }

    #[test]
    fn pause_stops_time_and_offers_resume_or_quit() {
        let mut p = Panel::new(7);
        p.input(Input::ShortPress);
        assert_eq!(p.active(), Some(PatternId::Blocks));
        p.back();
        assert!(p.paused());
        for _ in 0..100 {
            p.input(Input::Tick(500));
        }
        assert!(!p.over(), "no time passes while paused");
        p.input(Input::ShortPress);
        assert!(!p.paused(), "Resume is preselected");
        assert_eq!(p.active(), Some(PatternId::Blocks));

        p.pause();
        p.input(Input::WheelRight);
        p.input(Input::ShortPress);
        assert!(p.done(), "Quit finishes the sequence");
        assert!(!p.paused());
        p.pause();
        assert!(!p.paused(), "a finished sequence does not pause");

        let mut m = Panel::new(7);
        m.pause();
        m.input(Input::WheelLeft);
        m.input(Input::WheelLeft);
        m.pause();
        assert!(!m.paused(), "a second pause() resumes");
        assert_eq!(
            m.selector().selected(),
            0,
            "the wheel went to the overlay, not the menu"
        );
    }

    #[test]
    fn screens_stay_inside_the_safe_cutout() {
        use crate::frames::{BLACK, SAFE_RADIUS, WIDTH, inside_cutout};
        fn check(p: &Panel, what: &str) {
            let what = (what, p.active());
            let mut fb = [0u8; PIXELS];
            let shown = [0u8; PIXELS];
            let mut c = Canvas::new(&mut fb, &shown).unwrap();
            p.render_unmasked(&mut c);
            for (i, &px) in c.pixels().iter().enumerate() {
                let (x, y) = ((i % WIDTH) as i32, (i / WIDTH) as i32);
                assert!(
                    px == BLACK || inside_cutout(x, y, SAFE_RADIUS),
                    "{what:?}: pixel ({x}, {y}) outside the cut-out"
                );
            }
        }
        let mut p = Panel::new(3);
        check(&p, "menu");
        p.pause();
        check(&p, "pause");
        p.pause();
        // every pattern but the gap runner, whose columns and ground are scenery to the edges
        for idx in 0..PATTERN_COUNT {
            let id = PatternId::from_index(idx).unwrap();
            if id == PatternId::Glide {
                continue;
            }
            let mut p = Panel::new(3);
            p.selector.select(idx);
            p.input(Input::ShortPress);
            check(&p, "start");
            for wheel in [Input::WheelLeft, Input::WheelRight] {
                for _ in 0..40 {
                    p.input(wheel);
                }
                p.input(Input::Tick(33));
                check(&p, "wheel at an end");
            }
        }
    }

    #[test]
    fn end_of_run_overlay_times_out_back_to_menu() {
        let mut p = Panel::new(1);
        for _ in 0..5 {
            p.input(Input::WheelRight);
        }
        assert_eq!(p.selector().entry(), Entry::Pattern(PatternId::Descent));
        p.input(Input::ShortPress);
        assert_eq!(p.active(), Some(PatternId::Descent));
        for _ in 0..12 {
            p.input(Input::Tick(500));
            if p.over() {
                break;
            }
        }
        assert!(p.over(), "craft faults into the ground");
        let mut fb = [0u8; PIXELS];
        let shown = [0u8; PIXELS];
        {
            let mut c = Canvas::new(&mut fb, &shown).unwrap();
            p.render(&mut c);
        }
        p.input(Input::WheelLeft);
        assert!(p.over());
        p.input(Input::ShortPress);
        assert!(!p.over());
        assert_eq!(p.active(), None);
        assert_eq!(p.selector().selected(), 5);
    }
}
