use crate::{
    SoundLane, SoundLinkPacket, SoundLock, LEGACY_NUM_LANES, NUM_LANES, SOUND_LINK_MAGIC,
    SOUND_LINK_VERSION,
};

pub const LEGACY_SOUND_LINK_BYTES: usize = 48 + 48 * LEGACY_NUM_LANES;
const SNAPSHOT_MAGIC: u64 = u64::from_le_bytes(*b"GORGLNK2");

impl SoundLinkPacket {
    /// Read a little-endian UDP snapshot into the current eight-lane layout.
    ///
    /// Native UDP v2 and GORGLNK2 v1 supply only the first six lanes.
    pub fn from_le_bytes(buf: &[u8]) -> Result<Self, &'static str> {
        if !matches!(buf.len(), LEGACY_SOUND_LINK_BYTES | 432) {
            return Err("Invalid SoundLinkPacket byte length");
        }
        let magic = u64::from_le_bytes(buf[0..8].try_into().unwrap());
        let version = u32::from_le_bytes(buf[8..12].try_into().unwrap());
        let lane_count = match (magic, version) {
            (SOUND_LINK_MAGIC, SOUND_LINK_VERSION) => NUM_LANES,
            (SOUND_LINK_MAGIC, 2) | (SNAPSHOT_MAGIC, 1) => LEGACY_NUM_LANES,
            (SOUND_LINK_MAGIC | SNAPSHOT_MAGIC, _) => {
                return Err("Unsupported SoundLinkPacket version");
            }
            _ => return Err("Invalid SoundLinkPacket magic header"),
        };
        let bytes = u32::from_le_bytes(buf[12..16].try_into().unwrap()) as usize;
        if bytes != buf.len() || bytes != 48 + 48 * lane_count {
            return Err("Invalid SoundLinkPacket size header");
        }
        if buf[32] > 1 {
            return Err("Invalid SoundLinkPacket playing flag");
        }
        if buf[33..40] != [0; 7] {
            return Err("Non-zero SoundLinkPacket header padding");
        }

        let mut packet = Self {
            sequence: u64::from_le_bytes(buf[16..24].try_into().unwrap()),
            timestamp_ns: u64::from_le_bytes(buf[24..32].try_into().unwrap()),
            playing: buf[32],
            beat: f64::from_le_bytes(buf[40..48].try_into().unwrap()),
            ..Self::default()
        };
        for (record, lane) in buf[48..].chunks_exact(48).zip(&mut packet.lanes) {
            let read_f32 = |offset| f32::from_le_bytes(record[offset..offset + 4].try_into().unwrap());
            *lane = SoundLane {
                sound: SoundLock {
                    machine: i16::from_le_bytes(record[0..2].try_into().unwrap()),
                    mask: u16::from_le_bytes(record[2..4].try_into().unwrap()),
                    values: core::array::from_fn(|slot| read_f32(4 + slot * 4)),
                },
                gate: read_f32(36),
                velocity: read_f32(40),
                pitch: read_f32(44),
            };
        }
        Ok(packet)
    }
}
