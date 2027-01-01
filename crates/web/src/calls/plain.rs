//! A simple way to pack speech (IMA ADPCM), for browsers that have no better one. It takes four bits for every sample and
//! sounds like a good telephone.

/// Samples per second. A third of what the microphone delivers.
pub const RATE: u32 = 16_000;
/// How many samples of the microphone become one.
const THIRD: usize = 3;

const STEPS: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88, 97,
    107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658, 724, 796,
    876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428,
    4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493, 10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385,
    24623, 27086, 29794, 32767,
];
const TURNS: [i32; 8] = [-1, -1, -1, -1, 2, 4, 6, 8];

/// Where the curve is, and how steep it was lately. Both ends follow the same steps, so they stay together.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Curve {
    value: i32,
    turn: i32,
}

impl Curve {
    /// Goes one step on.
    fn follow(&mut self, code: u8) -> i32 {
        let step = STEPS[self.turn as usize];
        let mut change = step >> 3;
        for (bit, part) in [(4, step), (2, step >> 1), (1, step >> 2)] {
            if code & bit != 0 {
                change += part;
            }
        }
        self.value = (self.value + if code & 8 != 0 { -change } else { change }).clamp(-32_768, 32_767);
        self.turn = (self.turn + TURNS[usize::from(code & 7)]).clamp(0, STEPS.len() as i32 - 1);
        self.value
    }

    /// The step that comes closest to where the sound is.
    fn towards(&mut self, sample: i32) -> u8 {
        let step = STEPS[self.turn as usize];
        let mut left = sample - self.value;
        let mut code = if left < 0 { 8 } else { 0 };
        left = left.abs();
        for (bit, part) in [(4, step), (2, step >> 1), (1, step >> 2)] {
            if left >= part {
                code |= bit;
                left -= part;
            }
        }
        self.follow(code);
        code
    }
}

/// Packs what one microphone hears.
#[derive(Default)]
pub struct Packer(Curve);

impl Packer {
    /// `samples` are 48,000 per second, from -1 to 1. Every packet can be opened on its own.
    pub fn pack(&mut self, samples: &[f32]) -> Vec<u8> {
        let mut packet = Vec::with_capacity(3 + samples.len() / (2 * THIRD) + 1);
        packet.extend_from_slice(&(self.0.value as i16).to_be_bytes());
        packet.push(self.0.turn as u8);
        let mut half = None;
        for part in samples.chunks(THIRD) {
            let middle = part.iter().sum::<f32>() / part.len() as f32;
            let code = self.0.towards((middle.clamp(-1.0, 1.0) * 32_767.0) as i32);
            match half.take() {
                None => half = Some(code),
                Some(first) => packet.push(first << 4 | code),
            }
        }
        packet.extend(half.map(|first| first << 4));
        packet
    }
}

/// The samples in a packet, [`RATE`] of them per second.
pub fn unpack(packet: &[u8]) -> Vec<f32> {
    let Some(([high, low, turn], codes)) = packet.split_first_chunk::<3>() else { return Vec::new() };
    let mut curve = Curve {
        value: i16::from_be_bytes([*high, *low]).into(),
        turn: i32::from(*turn).min(STEPS.len() as i32 - 1),
    };
    let codes = codes.iter().flat_map(|byte| [byte >> 4, byte & 15]);
    codes.map(|code| curve.follow(code) as f32 / 32_768.0).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speech_stays_recognizable() {
        // Two tones that swell up and down, about what a voice does.
        let wave = |i: usize| {
            let t = i as f32 / 48_000.0;
            let swell = 0.5 - 0.5 * (t * 6.0 * std::f32::consts::TAU).cos();
            swell
                * (0.4 * (t * 220.0 * std::f32::consts::TAU).sin()
                    + 0.2 * (t * 900.0 * std::f32::consts::TAU).sin())
        };
        let said: Vec<f32> = (0..48_000).map(wave).collect();
        let mut packer = Packer::default();
        let packets: Vec<Vec<u8>> = said.chunks(960).map(|part| packer.pack(part)).collect();
        assert!(packets.iter().all(|p| p.len() == 3 + 160), "20 ms are 163 bytes");

        let heard: Vec<f32> = packets.iter().flat_map(|p| unpack(p)).collect();
        assert_eq!(heard.len(), RATE as usize);
        let (mut signal, mut noise) = (0.0, 0.0);
        for (i, heard) in heard.iter().enumerate() {
            let middle = (said[3 * i] + said[3 * i + 1] + said[3 * i + 2]) / 3.0;
            signal += middle * middle;
            noise += (middle - heard).powi(2);
        }
        let decibels = 10.0 * (signal / noise).log10();
        assert!(decibels > 20.0, "{decibels} dB");
    }

    #[test]
    fn a_packet_needs_no_other_one() {
        let mut packer = Packer::default();
        let loud: Vec<f32> = (0..960).map(|i| if i / 48 % 2 == 0 { 0.8 } else { -0.8 }).collect();
        packer.pack(&loud);
        let second = packer.pack(&loud);
        let after = unpack(&second);
        assert!(after.iter().any(|s| *s > 0.6) && after.iter().any(|s| *s < -0.6));
        assert_eq!(unpack(&second), after);
    }

    #[test]
    fn nonsense_does_no_harm() {
        assert!(unpack(&[]).is_empty() && unpack(&[1, 2]).is_empty());
        assert_eq!(unpack(&[0x80, 0, 255, 0xFF, 0xFF]).len(), 4);
        assert_eq!(Packer::default().pack(&[f32::NAN, 5.0, -5.0, 1.0]).len(), 4);
    }
}
