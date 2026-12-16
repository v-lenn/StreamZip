use std::collections::VecDeque;

const MAX_DT: f32 = 0.05;
const EPSILON_POS: f32 = 0.001;
const EPSILON_VEL: f32 = 0.002;
const SCROLL_EPSILON: f32 = 0.25;

pub const GUIDE_SECTION_COUNT: usize = 6;

/// Second-order spring-damper scalar for physical UI motion (pill switches, tab slider, drawers, accordions).
#[derive(Debug, Clone)]
pub struct SpringFloat {
    pub value: f32,
    pub target: f32,
    pub velocity: f32,
    stiffness: f32,
    damping: f32,
}

impl SpringFloat {
    pub fn new(initial: f32, stiffness: f32, damping: f32) -> Self {
        Self {
            value: initial,
            target: initial,
            velocity: 0.0,
            stiffness,
            damping,
        }
    }

    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    pub fn snap(&mut self, value: f32) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
    }

    pub fn step(&mut self, dt: f32) {
        let dt = dt.clamp(0.0, MAX_DT);
        if dt <= 0.0 || self.is_settled() {
            self.value = self.target;
            self.velocity = 0.0;
            return;
        }

        let sub_dt = dt * 0.5;
        for _ in 0..2 {
            let force = (self.target - self.value) * self.stiffness;
            let damping_force = self.velocity * self.damping;
            let accel = force - damping_force;
            self.velocity += accel * sub_dt;
            self.value += self.velocity * sub_dt;
        }

        if self.is_settled() {
            self.value = self.target;
            self.velocity = 0.0;
        }
    }

    pub fn is_settled(&self) -> bool {
        (self.target - self.value).abs() < EPSILON_POS && self.velocity.abs() < EPSILON_VEL
    }
}

/// Frame-rate independent exponential damper for hovers, progress fill, and live number count-ups.
#[derive(Debug, Clone)]
pub struct DampedFloat {
    pub value: f32,
    pub target: f32,
    lambda: f32,
    epsilon: f32,
}

impl DampedFloat {
    pub fn new(initial: f32, lambda: f32) -> Self {
        Self::with_epsilon(initial, lambda, 0.0005)
    }

    pub fn with_epsilon(initial: f32, lambda: f32, epsilon: f32) -> Self {
        Self {
            value: initial,
            target: initial,
            lambda,
            epsilon,
        }
    }

    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    pub fn snap(&mut self, value: f32) {
        self.value = value;
        self.target = value;
    }

    pub fn step(&mut self, dt: f32) {
        let dt = dt.clamp(0.0, MAX_DT);
        if dt <= 0.0 || self.is_settled() {
            self.value = self.target;
            return;
        }
        let alpha = 1.0 - (-self.lambda * dt).exp();
        self.value += (self.target - self.value) * alpha;
        if (self.target - self.value).abs() < self.epsilon {
            self.value = self.target;
        }
    }

    pub fn is_settled(&self) -> bool {
        (self.target - self.value).abs() < self.epsilon
    }
}

/// Interactive controls whose hover & feedback transitions interpolate smoothly across frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum ControlId {
    TabDrop = 0,
    TabClipboard = 1,
    TabUrls = 2,
    PrimaryAction = 3,
    CancelAction = 4,
    Dropzone = 5,
    BrowseOutput = 6,
    PickArchive = 7,
    PickUrlFile = 8,
    ReadClipboard = 9,
    OpenOutputFolder = 10,
    ToggleGuide = 11,
    TogglePrefs = 12,
    SwitchTerminal = 13,
    PastePatternExample = 14,
    ToggleVerify = 15,
    ToggleKeep = 16,
    ToggleJournal = 17,
    ToggleNoLog = 18,
    WinMinimize = 19,
    WinMaximize = 20,
    WinClose = 21,
    OpenFullGuide = 22,
    HideGuideBanner = 23,
    BackToUnpacker = 24,
    SaveDefaultDir = 25,
    ClearDefaultDir = 26,
    PrefModeGui = 27,
    PrefModeTui = 28,
    ClearArchive = 29,
    ClearUrlsFile = 30,
    ExpandAllFaq = 31,
    CollapseAllFaq = 32,
    Faq0 = 33,
    Faq1 = 34,
    Faq2 = 35,
    Faq3 = 36,
    Faq4 = 37,
    Faq5 = 38,
    CopyCmd0 = 39,
    CopyCmd1 = 40,
    CopyCmd2 = 41,
    CopyCmd3 = 42,
    CopyCmd4 = 43,
    LogsBox = 44,
    UrlsEditor = 45,
    Count = 46,
}

const CONTROL_COUNT: usize = ControlId::Count as usize;

/// Fixed-capacity telemetry sparkline ring buffer for transfer speed.
#[derive(Debug, Clone)]
pub struct SparklineHistory {
    samples: VecDeque<f32>,
    capacity: usize,
    sample_accum: f32,
    sample_interval: f32,
    peak_mbps: f32,
}

impl SparklineHistory {
    pub fn new(capacity: usize, sample_interval: f32) -> Self {
        Self {
            samples: VecDeque::with_capacity(capacity),
            capacity,
            sample_accum: 0.0,
            sample_interval,
            peak_mbps: 10.0,
        }
    }

    pub fn reset(&mut self) {
        self.samples.clear();
        self.sample_accum = 0.0;
        self.peak_mbps = 10.0;
    }

    pub fn tick(&mut self, dt: f32, current_mbps: f32, active: bool) {
        if !active {
            return;
        }
        self.sample_accum += dt.clamp(0.0, MAX_DT);
        if self.sample_accum >= self.sample_interval {
            self.sample_accum -= self.sample_interval;
            if self.samples.len() >= self.capacity {
                self.samples.pop_front();
            }
            let clamped = current_mbps.max(0.0);
            self.samples.push_back(clamped);
            let max_in_buf = self.samples.iter().copied().fold(8.0_f32, f32::max);
            self.peak_mbps = (self.peak_mbps * 0.85 + max_in_buf * 0.15).max(5.0);
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = f32> + '_ {
        self.samples.iter().copied()
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn peak_mbps(&self) -> f32 {
        self.peak_mbps
    }
}

/// Complete animation state for StreamZip GUI. Sleeps at 0% CPU when all animations settle.
#[derive(Debug, Clone)]
pub struct GuiMotion {
    pub tab_slider: SpringFloat,
    pub guide_open: SpringFloat,
    pub prefs_open: SpringFloat,
    pub toggle_verify: SpringFloat,
    pub toggle_keep: SpringFloat,
    pub toggle_journal: SpringFloat,
    pub toggle_no_log: SpringFloat,
    pub guide_sections: [SpringFloat; GUIDE_SECTION_COUNT],
    pub dropzone_hover: DampedFloat,
    pub progress_fill: DampedFloat,
    pub reclaim_fill: DampedFloat,
    pub throughput_mbps: DampedFloat,
    pub count_pct: DampedFloat,
    pub count_reclaimed_mb: DampedFloat,
    pub count_processed_mb: DampedFloat,
    pub count_files: DampedFloat,
    pub completion_flash: DampedFloat,
    pub job_active_blend: DampedFloat,
    pub page_blend: DampedFloat,
    pub copy_flash: DampedFloat,
    pub scroll_main_remaining: f32,
    pub scroll_logs_remaining: f32,
    pub pulse_phase: f32,
    pub shimmer_phase: f32,
    pub sparkline: SparklineHistory,
    hovers: [DampedFloat; CONTROL_COUNT],
}

impl Default for GuiMotion {
    fn default() -> Self {
        Self::new()
    }
}

impl GuiMotion {
    pub fn new() -> Self {
        Self {
            tab_slider: SpringFloat::new(0.0, 310.0, 31.0),
            guide_open: SpringFloat::new(0.0, 260.0, 32.5),
            prefs_open: SpringFloat::new(0.0, 260.0, 32.5),
            toggle_verify: SpringFloat::new(0.0, 360.0, 28.0),
            toggle_keep: SpringFloat::new(0.0, 360.0, 28.0),
            toggle_journal: SpringFloat::new(0.0, 360.0, 28.0),
            toggle_no_log: SpringFloat::new(0.0, 360.0, 28.0),
            guide_sections: std::array::from_fn(|i| {
                SpringFloat::new(if i == 0 { 1.0 } else { 0.0 }, 260.0, 32.5)
            }),
            dropzone_hover: DampedFloat::new(0.0, 14.0),
            progress_fill: DampedFloat::new(0.0, 9.5),
            reclaim_fill: DampedFloat::new(0.0, 8.0),
            throughput_mbps: DampedFloat::with_epsilon(0.0, 7.5, 0.02),
            count_pct: DampedFloat::with_epsilon(0.0, 9.0, 0.03),
            count_reclaimed_mb: DampedFloat::with_epsilon(0.0, 7.5, 0.05),
            count_processed_mb: DampedFloat::with_epsilon(0.0, 8.0, 0.05),
            count_files: DampedFloat::with_epsilon(0.0, 10.0, 0.25),
            completion_flash: DampedFloat::new(0.0, 3.0),
            job_active_blend: DampedFloat::new(0.0, 9.0),
            page_blend: DampedFloat::with_epsilon(1.0, 14.0, 0.002),
            copy_flash: DampedFloat::new(0.0, 2.2),
            scroll_main_remaining: 0.0,
            scroll_logs_remaining: 0.0,
            pulse_phase: 0.0,
            shimmer_phase: 0.0,
            sparkline: SparklineHistory::new(56, 0.22),
            hovers: std::array::from_fn(|_| DampedFloat::new(0.0, 18.0)),
        }
    }

    pub fn set_hover(&mut self, id: ControlId, hovered: bool) {
        let idx = id as usize;
        if idx < CONTROL_COUNT {
            self.hovers[idx].set_target(if hovered { 1.0 } else { 0.0 });
        }
    }

    pub fn hover(&self, id: ControlId) -> f32 {
        let idx = id as usize;
        if idx < CONTROL_COUNT {
            self.hovers[idx].value.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    pub fn push_scroll_impulse(&mut self, is_logs: bool, delta_y_px: f32) {
        let target = if is_logs {
            &mut self.scroll_logs_remaining
        } else {
            &mut self.scroll_main_remaining
        };
        // If reversing direction mid-glide, trim opposite inertia so reversal feels crisp immediately.
        if (*target * delta_y_px) < 0.0 {
            *target *= 0.25;
        }
        *target = (*target + delta_y_px).clamp(-1400.0, 1400.0);
    }

    /// Consumes a smooth frame slice of remaining scroll inertia for main & logs scrollables.
    pub fn consume_scroll_step(&mut self, dt: f32) -> (f32, f32) {
        let dt = dt.clamp(0.0, MAX_DT);
        let alpha = 1.0 - (-15.0 * dt).exp();

        let step_one = |rem: &mut f32| -> f32 {
            if rem.abs() <= SCROLL_EPSILON {
                let final_step = *rem;
                *rem = 0.0;
                return final_step;
            }
            let step = *rem * alpha;
            *rem -= step;
            if rem.abs() <= SCROLL_EPSILON {
                let extra = *rem;
                *rem = 0.0;
                step + extra
            } else {
                step
            }
        };

        (
            step_one(&mut self.scroll_main_remaining),
            step_one(&mut self.scroll_logs_remaining),
        )
    }

    pub fn trigger_page_transition(&mut self) {
        self.page_blend.snap(0.0);
        self.page_blend.set_target(1.0);
    }

    pub fn trigger_copy_feedback(&mut self) {
        self.copy_flash.snap(1.0);
        self.copy_flash.set_target(0.0);
    }

    pub fn trigger_completion(&mut self, files_count: u64, reclaimed_bytes: u64, processed_bytes: u64) {
        self.progress_fill.set_target(1.0);
        self.count_pct.set_target(100.0);
        self.count_files.set_target(files_count as f32);
        self.count_reclaimed_mb
            .set_target(reclaimed_bytes as f32 / 1_048_576.0);
        if processed_bytes > 0 {
            self.count_processed_mb
                .set_target(processed_bytes as f32 / 1_048_576.0);
        }
        self.completion_flash.snap(1.0);
        self.completion_flash.set_target(0.0);
        self.job_active_blend.set_target(0.0);
        self.throughput_mbps.set_target(0.0);
    }

    pub fn reset_for_new_job(&mut self) {
        self.progress_fill.snap(0.0);
        self.reclaim_fill.snap(0.0);
        self.throughput_mbps.snap(0.0);
        self.count_pct.snap(0.0);
        self.count_reclaimed_mb.snap(0.0);
        self.count_processed_mb.snap(0.0);
        self.count_files.snap(0.0);
        self.completion_flash.snap(0.0);
        self.job_active_blend.set_target(1.0);
        self.pulse_phase = 0.0;
        self.shimmer_phase = 0.0;
        self.sparkline.reset();
    }

    pub fn step(&mut self, dt: f32, job_active: bool) {
        let dt = dt.clamp(0.0, MAX_DT);
        self.tab_slider.step(dt);
        self.guide_open.step(dt);
        self.prefs_open.step(dt);
        self.toggle_verify.step(dt);
        self.toggle_keep.step(dt);
        self.toggle_journal.step(dt);
        self.toggle_no_log.step(dt);
        for sec in &mut self.guide_sections {
            sec.step(dt);
        }
        self.dropzone_hover.step(dt);
        self.progress_fill.step(dt);
        self.reclaim_fill.step(dt);
        self.throughput_mbps.step(dt);
        self.count_pct.step(dt);
        self.count_reclaimed_mb.step(dt);
        self.count_processed_mb.step(dt);
        self.count_files.step(dt);
        self.completion_flash.step(dt);
        self.page_blend.step(dt);
        self.copy_flash.step(dt);
        self.job_active_blend
            .set_target(if job_active { 1.0 } else { 0.0 });
        self.job_active_blend.step(dt);

        for h in &mut self.hovers {
            h.step(dt);
        }

        if job_active {
            self.pulse_phase = (self.pulse_phase + dt * 3.0) % std::f32::consts::TAU;
            self.shimmer_phase = (self.shimmer_phase + dt * 0.65) % 1.0;
        } else if self.job_active_blend.is_settled() {
            self.pulse_phase = 0.0;
        }

        self.sparkline
            .tick(dt, self.throughput_mbps.value, job_active);
    }

    pub fn is_animating(&self, job_active: bool) -> bool {
        if job_active {
            return true;
        }
        if self.scroll_main_remaining.abs() > 0.01 || self.scroll_logs_remaining.abs() > 0.01 {
            return true;
        }
        if !self.tab_slider.is_settled()
            || !self.guide_open.is_settled()
            || !self.prefs_open.is_settled()
            || !self.toggle_verify.is_settled()
            || !self.toggle_keep.is_settled()
            || !self.toggle_journal.is_settled()
            || !self.toggle_no_log.is_settled()
            || self.guide_sections.iter().any(|s| !s.is_settled())
            || !self.dropzone_hover.is_settled()
            || !self.progress_fill.is_settled()
            || !self.reclaim_fill.is_settled()
            || !self.throughput_mbps.is_settled()
            || !self.count_pct.is_settled()
            || !self.count_reclaimed_mb.is_settled()
            || !self.count_processed_mb.is_settled()
            || !self.count_files.is_settled()
            || !self.completion_flash.is_settled()
            || !self.page_blend.is_settled()
            || !self.copy_flash.is_settled()
            || !self.job_active_blend.is_settled()
        {
            return true;
        }
        self.hovers.iter().any(|h| !h.is_settled())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_motion_settles_to_idle_and_tracks_animations() {
        let mut m = GuiMotion::new();
        assert!(!m.is_animating(false));
        assert!(m.is_animating(true));

        m.tab_slider.set_target(2.0);
        m.guide_open.set_target(1.0);
        m.toggle_verify.set_target(1.0);
        m.toggle_no_log.set_target(1.0);
        m.guide_sections[2].set_target(1.0);
        m.count_pct.set_target(100.0);
        m.push_scroll_impulse(false, 180.0);
        m.set_hover(ControlId::PrimaryAction, true);
        assert!(m.is_animating(false));

        let mut scrolled_total = 0.0;
        for _ in 0..240 {
            let (dy, _) = m.consume_scroll_step(1.0 / 60.0);
            scrolled_total += dy;
            m.step(1.0 / 60.0, false);
        }

        assert!((scrolled_total - 180.0).abs() < 0.5);
        assert!((m.tab_slider.value - 2.0).abs() < 0.01);
        assert!((m.guide_open.value - 1.0).abs() < 0.01);
        assert!((m.toggle_verify.value - 1.0).abs() < 0.01);
        assert!((m.toggle_no_log.value - 1.0).abs() < 0.01);
        assert!((m.guide_sections[2].value - 1.0).abs() < 0.01);
        assert!((m.count_pct.value - 100.0).abs() < 0.05);
        assert!((m.hover(ControlId::PrimaryAction) - 1.0).abs() < 0.01);
        assert!(!m.is_animating(false));
    }

    #[test]
    fn test_sparkline_bounded_capacity_and_peak() {
        let mut s = SparklineHistory::new(4, 0.25);
        for v in [10.0, 20.0, 40.0, 80.0, 12.0] {
            for _ in 0..5 {
                s.tick(0.05, v, true);
            }
        }
        assert_eq!(s.len(), 4);
        let collected: Vec<f32> = s.iter().collect();
        assert_eq!(collected, vec![20.0, 40.0, 80.0, 12.0]);
        assert!(s.peak_mbps() >= 20.0);
    }
}
