//! How good the pictures of a call through the server can be. Everything takes one road there: when it gets full, what is
//! said would arrive later and later. So the devices tell each other what they have got, and whoever sends takes less room
//! as soon as they fall behind.

use std::collections::VecDeque;

/// Less than this is not worth looking at.
const FLOOR: f64 = 90_000.0;
/// Something that works nearly everywhere.
const START: f64 = 420_000.0;
const MOST: f64 = 1_400_000.0;
/// What the sound takes, with everything around it.
const SPEECH: f64 = 50_000.0;

/// How long things are allowed to wait on the way, in milliseconds. After more than the second one, no pictures are sent
/// until the road is free again.
const SOME: f64 = 140.0;
const MUCH: f64 = 300.0;
/// A large picture takes a while to arrive, without anything being wrong.
const LARGE: f64 = 250.0;

/// Sound overtakes pictures on the way, so the two are measured apart.
pub const SOUND: usize = 0;
pub const PICTURE: usize = 1;

/// How to pack pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Aim {
    /// Per second. Zero means none for now.
    pub bits: u32,
    /// The longer edge.
    pub edge: u32,
    /// Pictures per second.
    pub rate: u32,
}

const NONE: Aim = Aim { bits: 0, edge: 0, rate: 1 };

/// What to do with so many bits per second, the best first: the longer edge, and pictures per second.
type Steps = &'static [(f64, u32, u32)];
const CAMERA: Steps =
    &[(800_000.0, 1_280, 30), (520_000.0, 960, 25), (260_000.0, 640, 24), (150_000.0, 480, 18), (0.0, 320, 12)];
/// Words on a screen have to stay sharp. They can do with fewer pictures.
const SCREEN: Steps = &[(700_000.0, 1_600, 12), (300_000.0, 1_280, 8), (0.0, 1_280, 3)];

/// Another size begins with a picture that stands on its own, and those are large. So it does not change back and forth.
#[derive(Debug)]
struct Stairs {
    steps: Steps,
    at: usize,
    since: f64,
    /// Since when there has been enough for this step.
    fine_at: f64,
}

impl Stairs {
    fn new(steps: Steps, now: f64) -> Self {
        let at = steps.iter().position(|step| START >= step.0).unwrap_or(0);
        Self { steps, at, since: now, fine_at: now }
    }

    fn aim(&mut self, bits: f64, now: f64) -> Aim {
        let needs = self.steps[self.at].0;
        if bits >= needs {
            self.fine_at = now;
        }
        let down = bits < 0.7 * needs || now - self.fine_at > 7_000.0;
        let up = self.at > 0 && bits > 1.15 * self.steps[self.at - 1].0 && now - self.since > 4_000.0;
        if down {
            self.at = self.steps.iter().position(|step| bits >= step.0).unwrap_or(self.steps.len() - 1);
        } else if up {
            self.at -= 1;
        }
        if down || up {
            (self.since, self.fine_at) = (now, now);
        }
        let (_, edge, rate) = self.steps[self.at];
        Aim { bits: bits as u32, edge, rate }
    }
}

/// What somebody says about my packets.
#[derive(Debug, Clone, Copy, Default)]
pub struct Report {
    /// When the newest sound and the newest picture that they have got were recorded. Zero means that they have none.
    pub got: [f64; 2],
    /// How many bytes they have got in all, and when that was, on their clock.
    pub bytes: f64,
    pub clock: f64,
}

/// How far one receiver is behind, in milliseconds.
#[derive(Debug, Default)]
struct Lag {
    /// The best that this road can do. It rises slowly, in case the road itself has changed.
    usual: [Option<f64>; 2],
    /// How much longer it takes right now.
    extra: [f64; 2],
    heard_at: f64,
    /// When something arrived, and how much there was by then.
    arrived: VecDeque<(f64, f64)>,
}

impl Lag {
    fn worst(&self, now: f64) -> f64 {
        // Not a word for a while: whatever they would say is stuck as well.
        let silent = now - self.heard_at - 1_400.0;
        self.extra[SOUND].max(self.extra[PICTURE] - LARGE).max(silent)
    }

    /// Bits per second that really arrive.
    fn through(&self) -> Option<f64> {
        let ((from, before), (to, after)) = (self.arrived.front()?, self.arrived.back()?);
        (to - from > 500.0).then(|| (after - before) * 8_000.0 / (to - from))
    }
}

/// Watches everybody who gets the same pictures. The slowest one counts.
#[derive(Debug)]
pub struct Pace {
    bits: f64,
    /// What may still be on its way: when it was recorded, and when it was sent.
    sent: [VecDeque<(f64, f64)>; 2],
    lags: Vec<(u128, Lag)>,
    /// This much was too much, at that time.
    limit: Option<(f64, f64)>,
    changed_at: f64,
    calm_since: f64,
    paused_at: Option<f64>,
    camera: Stairs,
    screen: Stairs,
}

impl Pace {
    pub fn new(now: f64) -> Self {
        Self {
            bits: START,
            sent: Default::default(),
            lags: Vec::new(),
            limit: None,
            changed_at: now,
            calm_since: now,
            paused_at: None,
            camera: Stairs::new(CAMERA, now),
            screen: Stairs::new(SCREEN, now),
        }
    }

    /// The connection is a new one, so nothing is on its way any more.
    pub fn start_over(&mut self, now: f64) {
        self.sent = Default::default();
        self.lags.clear();
        (self.changed_at, self.calm_since, self.paused_at) = (now, now, None);
    }

    /// Something has left this device. `at` is when it was recorded.
    pub fn sent(&mut self, lane: usize, at: f64, now: f64) {
        let sent = &mut self.sent[lane];
        let at = sent.back().map_or(at, |(last, _)| at.max(*last));
        sent.push_back((at, now));
        if sent.len() > 600 {
            sent.pop_front();
        }
    }

    pub fn report(&mut self, who: u128, report: Report, now: f64) {
        let at = self.lags.iter().position(|(id, _)| *id == who).unwrap_or_else(|| {
            self.lags.push((who, Lag::default()));
            self.lags.len() - 1
        });
        let lag = &mut self.lags[at].1;
        lag.heard_at = now;
        for lane in [SOUND, PICTURE] {
            let sent = &self.sent[lane];
            let next = sent.get(sent.partition_point(|(at, _)| *at <= report.got[lane]));
            lag.extra[lane] = match next {
                // How long the next one has been on its way.
                Some((_, left)) if report.got[lane] > 0.0 => {
                    let takes = now - left;
                    let usual = lag.usual[lane].map_or(takes, |usual| (usual + 1.5).min(takes));
                    lag.usual[lane] = Some(usual);
                    takes - usual
                }
                _ => 0.0,
            };
        }
        lag.arrived.push_back((report.clock, report.bytes));
        while lag.arrived.len() > 2 && report.clock - lag.arrived[1].0 > 900.0 {
            lag.arrived.pop_front();
        }
    }

    pub fn forget(&mut self, who: u128) {
        self.lags.retain(|(id, _)| *id != who);
    }

    /// Has to be called a few times per second. `waiting` is what is still on this device, in bytes, and `streams` how many
    /// kinds of pictures I send.
    pub fn tick(&mut self, waiting: usize, streams: usize, now: f64) {
        let queued = waiting as f64 * 8_000.0 / self.bits - LARGE;
        let worst = self.lags.iter().map(|(_, lag)| lag.worst(now)).fold(queued, f64::max);
        let since = now - self.changed_at;
        match self.paused_at {
            Some(_) if worst < SOME / 2.0 => {
                (self.paused_at, self.changed_at, self.calm_since) = (None, now, now);
            }
            // It is taking long, so the road must have got much narrower.
            Some(at) if now - at > 2_500.0 && self.changed_at <= at => self.take_less(0.5 * self.bits, now),
            Some(_) => {}
            None if worst > SOME => {
                self.calm_since = now;
                // It takes a moment until they notice that less is coming.
                if since > 1_200.0 {
                    let slow = self.lags.iter().filter(|(_, lag)| lag.worst(now) > SOME);
                    let through = slow.filter_map(|(_, lag)| lag.through()).reduce(f64::min);
                    let fits = through.map(|through| (through - SPEECH).max(0.0) / streams.max(1) as f64);
                    self.limit = fits.map(|fits| (fits, now));
                    self.take_less(fits.map_or(0.7 * self.bits, |fits| 0.85 * fits), now);
                }
                if worst > MUCH {
                    self.paused_at = Some(now);
                }
            }
            None if worst < SOME / 2.0 && now - self.calm_since > 2_500.0 && since > 1_000.0 => {
                // Close to what was too much before, it only feels its way forward.
                let close = |(limit, at): (f64, f64)| self.bits > 0.85 * limit && now - at < 40_000.0;
                let more = if self.limit.is_some_and(close) { 1.02 } else { 1.12 };
                (self.bits, self.changed_at) = ((self.bits * more).min(MOST), now);
            }
            None => {}
        }
    }

    fn take_less(&mut self, bits: f64, now: f64) {
        self.bits = bits.clamp(0.5 * self.bits, 0.9 * self.bits).max(FLOOR);
        self.changed_at = now;
    }

    /// `receivers` share the road back from the server, so everybody gets less when there are many.
    pub fn camera(&mut self, receivers: usize, now: f64) -> Aim {
        let most = match receivers {
            0..=1 => 1_100_000.0,
            2..=3 => 500_000.0,
            _ => 260_000.0,
        };
        let aim = self.camera.aim(self.bits.min(most), now);
        if self.paused_at.is_some() { NONE } else { aim }
    }

    pub fn screen(&mut self, now: f64) -> Aim {
        let aim = self.screen.aim(self.bits, now);
        if self.paused_at.is_some() { NONE } else { aim }
    }
}

/// Lets pieces of pictures go one after the other instead of all at once, so that no word has to wait behind them.
#[derive(Debug)]
pub struct Gate {
    /// Bytes per millisecond.
    flow: f64,
    credit: f64,
    at: f64,
}

impl Gate {
    pub fn new(now: f64) -> Self {
        Self { flow: 30.0, credit: 0.0, at: now }
    }

    /// `bits` is what all pictures together take per second. They may go a bit faster than that, or the queue would never
    /// get shorter.
    pub fn open_for(&mut self, bits: u32) {
        self.flow = (f64::from(bits) * 1.4 / 8_000.0).max(20.0);
    }

    /// Whether the next piece may go.
    pub fn pass(&mut self, bytes: usize, now: f64) -> bool {
        self.credit = (self.credit + (now - self.at).max(0.0) * self.flow).min(self.flow * 40.0);
        self.at = now;
        if self.credit <= 0.0 {
            return false;
        }
        self.credit -= bytes as f64;
        true
    }

    /// How long it takes until so many bytes have gone, in milliseconds.
    pub fn time_for(&self, bytes: usize) -> f64 {
        bytes as f64 / self.flow
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What happened during the second half of a call.
    #[derive(Debug)]
    struct Result {
        /// The average of what was sent per second.
        bits: f64,
        /// How long sound took, without the length of the road itself: 19 out of 20 packets took less.
        late: f64,
        /// How often the size of the pictures changed.
        sizes: usize,
    }

    /// A whole call: a voice and a camera, on a road that is 120 ms long and carries so many bits per second at a time.
    /// The first picture of every size is a large one.
    fn call(capacity: impl Fn(f64) -> f64, seconds: usize) -> Result {
        const LONG: f64 = 120.0;
        const PIECE: f64 = 2_000.0;
        let (mut pace, mut gate) = (Pace::new(0.0), Gate::new(0.0));
        let mut queue: VecDeque<(f64, f64)> = VecDeque::new();
        // When the road is free again, and what is on it: when it arrives, whether it is sound, its size and its age.
        let (mut free, mut road) = (0.0f64, VecDeque::new());
        let (mut got, mut bytes, mut told) = ([0.0f64; 2], 0.0, 0.0);
        let mut reports = VecDeque::new();
        let (mut aim, mut edge, mut last_picture) = (pace.camera(1, 0.0), 0, 0.0);
        let (mut bits, mut late, mut sizes) = (0.0, Vec::new(), 0);

        for step in 0..seconds * 50 {
            let now = step as f64 * 20.0;
            let second_half = step > seconds * 25;
            let mut go = |sound: bool, size: f64, at: f64| {
                free = free.max(now);
                while capacity(free) == 0.0 {
                    free += 5.0;
                }
                free += size * 8_000.0 / capacity(free);
                road.push_back((free + LONG, sound, size, at));
            };
            go(true, 115.0, now);
            pace.sent(SOUND, now, now);
            let waiting =
                |queue: &VecDeque<(f64, f64)>| queue.iter().map(|(size, _)| *size as usize).sum::<usize>();
            let due = aim.bits > 0 && now - last_picture > 700.0 / f64::from(aim.rate);
            if due && gate.time_for(waiting(&queue)) < 200.0 {
                let mut size = f64::from(aim.bits) / 8_000.0 * (now - last_picture).min(100.0);
                last_picture = now;
                if edge != aim.edge {
                    (edge, size) = (aim.edge, size * 8.0);
                    sizes += usize::from(second_half);
                }
                while size > 0.0 {
                    queue.push_back((size.min(PIECE), if size > PIECE { 0.0 } else { now }));
                    size -= PIECE;
                }
            }
            while let Some((size, ends)) =
                queue.front().copied().filter(|(size, _)| gate.pass(*size as usize, now))
            {
                queue.pop_front();
                go(false, size, ends);
                if ends > 0.0 {
                    pace.sent(PICTURE, ends, now);
                }
                if second_half {
                    bits += size * 8.0;
                }
            }

            while let Some((arrived, sound, size, at)) = road.front().copied().filter(|(at, ..)| *at <= now) {
                road.pop_front();
                bytes += size;
                let lane = if sound { SOUND } else { PICTURE };
                got[lane] = got[lane].max(at);
                if sound && second_half {
                    late.push(arrived - at - LONG);
                }
                if arrived - told > 300.0 {
                    told = arrived;
                    reports.push_back((arrived + LONG, Report { got, bytes, clock: arrived }));
                }
            }
            while let Some((_, report)) = reports.front().copied().filter(|(at, _)| *at <= now) {
                reports.pop_front();
                pace.report(1, report, now);
            }
            if step % 10 == 0 {
                pace.tick(waiting(&queue), 1, now);
                aim = pace.camera(1, now);
                gate.open_for(aim.bits);
            }
        }
        late.sort_by(f64::total_cmp);
        Result { bits: bits / (seconds / 2) as f64, late: late[late.len() * 19 / 20], sizes }
    }

    #[test]
    fn a_good_road_is_used() {
        let result = call(|_| 8_000_000.0, 60);
        assert!(result.bits > 1_000_000.0 && result.late < 20.0, "{result:?}");
    }

    #[test]
    fn a_narrow_road_is_used_but_not_flooded() {
        for capacity in [200_000.0, 300_000.0, 450_000.0, 600_000.0, 1_000_000.0] {
            let result = call(|_| capacity, 120);
            assert!(result.bits > 0.6 * (capacity - SPEECH), "{result:?} on a road for {capacity}");
            assert!(result.late < 220.0, "{result:?} on a road for {capacity}");
            assert!(result.sizes < 6, "{result:?} on a road for {capacity}");
        }
    }

    #[test]
    fn it_gets_better_again_after_a_bad_stretch() {
        let bad = |now: f64| (10_000.0..20_000.0).contains(&now);
        let result = call(|now| if bad(now) { 120_000.0 } else { 4_000_000.0 }, 90);
        assert!(result.bits > 800_000.0 && result.late < 20.0, "{result:?}");
    }

    #[test]
    fn short_stalls_do_not_ruin_it() {
        // Every four seconds, nothing moves for 150 ms. Wi-Fi does that.
        let result = call(|now| if now % 4_000.0 < 150.0 { 0.0 } else { 5_000_000.0 }, 120);
        assert!(result.bits > 400_000.0, "{result:?}");
    }

    #[test]
    fn silence_means_trouble() {
        let mut pace = Pace::new(0.0);
        pace.sent(SOUND, 10.0, 10.0);
        pace.report(1, Report { got: [5.0, 0.0], ..Report::default() }, 100.0);
        pace.tick(0, 1, 200.0);
        assert!(pace.camera(1, 200.0).bits > 0);
        pace.tick(0, 1, 5_000.0);
        assert_eq!(pace.camera(1, 5_000.0), NONE);
        assert_eq!(pace.screen(5_000.0), NONE);
        // They left, so there is nobody to wait for.
        pace.forget(1);
        pace.tick(0, 1, 5_200.0);
        assert!(pace.camera(1, 5_200.0).bits > 0);
    }

    #[test]
    fn a_pause_is_not_a_delay() {
        let mut pace = Pace::new(0.0);
        let report = |got: f64| Report { got: [got, 0.0], ..Report::default() };
        pace.sent(SOUND, 1.0, 1.0);
        pace.sent(SOUND, 21.0, 21.0);
        pace.report(1, report(1.0), 121.0);
        pace.report(1, report(21.0), 400.0);
        // Muted for a long time, and now they speak again.
        pace.sent(SOUND, 60_000.0, 60_000.0);
        pace.report(1, report(21.0), 60_110.0);
        pace.tick(0, 1, 60_120.0);
        assert_eq!(pace.lags[0].1.extra[SOUND], 8.5);
        assert!(pace.camera(1, 60_120.0).bits > 0);
    }

    #[test]
    fn what_waits_here_counts_too() {
        let mut pace = Pace::new(0.0);
        pace.tick(15_000, 1, 1_500.0);
        assert!(pace.camera(1, 1_500.0).bits > 0, "one large picture is nothing special");
        pace.tick(200_000, 1, 3_000.0);
        assert_eq!(pace.camera(1, 3_000.0), NONE);
        pace.start_over(3_500.0);
        assert!((1..=260_000).contains(&pace.camera(5, 3_500.0).bits));
        assert!(pace.camera(1, 3_500.0).bits < START as u32, "it remembers that this road is narrow");
    }

    #[test]
    fn large_pictures_leave_piece_by_piece() {
        let mut gate = Gate::new(0.0);
        gate.open_for(400_000);
        // 70 bytes per millisecond, so 40 kB take more than half a second.
        let (mut left, mut now) = (20, 0.0);
        while left > 0 {
            now += 10.0;
            while left > 0 && gate.pass(2_000, now) {
                left -= 1;
            }
        }
        assert!((450.0..650.0).contains(&now), "{now} ms");
        assert!((450.0..650.0).contains(&gate.time_for(40_000)));
        // Nothing is saved up for later.
        now += 60_000.0;
        let burst = (0..100).take_while(|_| gate.pass(2_000, now)).count();
        assert!(burst <= 3, "{burst} pieces at once");
    }
}
