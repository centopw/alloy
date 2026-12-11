//! WebM → Ogg remux for voice notes.
//!
//! The in-app recorder captures `audio/webm;codecs=opus` on Chromium WebViews (Windows,
//! Android), and Telegram only treats a voice note as one when the file is Ogg/Opus.
//! Transcoding would degrade the audio and cost time on the send path, so this module only
//! rewraps: the Opus packets, their order and their bytes are untouched and only the container
//! changes.
//!
//! The reader is a small EBML walker that tolerates what `MediaRecorder` writes live — a
//! `Segment` and `Cluster` with unknown size, which end where the next level-1 element begins —
//! and both `SimpleBlock` and `BlockGroup` frames. Only the elements the remux needs are
//! decoded: `Tracks` (the single Opus track and its `CodecPrivate`) and `Cluster` blocks.
//! Everything else is skipped by its stated size.
//!
//! Granule positions come from each packet's TOC, not from the WebM timecodes: Opus packets
//! carry their own frame count and frame duration, so the sample position of every page is
//! exact even when a live stream never wrote block durations.

/// EBML header.
const ID_EBML: u32 = 0x1A45_DFA3;
/// Level-1 segment.
const ID_SEGMENT: u32 = 0x1853_8067;
/// Segment ≥ Info.
const ID_INFO: u32 = 0x1549_A966;
/// Segment ≥ Tracks.
const ID_TRACKS: u32 = 0x1654_AE6B;
/// Segment ≥ Cluster.
const ID_CLUSTER: u32 = 0x1F43_B675;
/// Tracks ≥ TrackEntry.
const ID_TRACK_ENTRY: u32 = 0x00AE;
/// TrackEntry ≥ TrackNumber.
const ID_TRACK_NUMBER: u32 = 0x00D7;
/// TrackEntry ≥ TrackType (2 = audio).
const ID_TRACK_TYPE: u32 = 0x0083;
/// TrackEntry ≥ CodecID.
const ID_CODEC_ID: u32 = 0x0086;
/// TrackEntry ≥ CodecPrivate.
const ID_CODEC_PRIVATE: u32 = 0x63A2;
/// TrackEntry ≥ Audio.
const ID_AUDIO: u32 = 0x00E1;
/// Audio ≥ Channels.
const ID_CHANNELS: u32 = 0x009F;
/// Cluster ≥ SimpleBlock.
const ID_SIMPLE_BLOCK: u32 = 0x00A3;
/// Cluster ≥ BlockGroup.
const ID_BLOCK_GROUP: u32 = 0x00A0;
/// BlockGroup ≥ Block.
const ID_BLOCK: u32 = 0x00A1;

/// Other level-1 elements. Under an unknown-size `Segment`, one of these means the segment
/// ended and the walk stops without consuming it.
const LEVEL_1_SIBLINGS: [u32; 8] = [
    0x1C53_BB6B, // Cues
    0x114D_9B74, // SeekHead
    0x1043_A770, // Chapters
    0x1941_A469, // Attachments
    0x1254_C367, // Tags
    ID_CLUSTER,
    ID_TRACKS,
    ID_INFO,
];

/// Why a remux failed. Every variant is reachable from input bytes; none is a programmer error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RemuxError {
    /// The bytes end before the element they describe.
    Truncated,
    /// An element header or size is not valid EBML.
    Ebml(&'static str),
    /// The file has no Opus audio track.
    NoOpusTrack,
    /// A track other than the single Opus audio track is present.
    Track(&'static str),
    /// A block does not parse as a WebM audio block.
    Block(&'static str),
    /// The Opus data (CodecPrivate, TOC or packet size) is malformed.
    Opus(&'static str),
    /// The track exists but carries no audio packets.
    Empty,
}

impl std::fmt::Display for RemuxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Truncated => f.write_str("input ends inside an element"),
            Self::Ebml(why) => write!(f, "invalid EBML: {why}"),
            Self::NoOpusTrack => f.write_str("no Opus audio track"),
            Self::Track(why) => write!(f, "unsupported track layout: {why}"),
            Self::Block(why) => write!(f, "invalid block: {why}"),
            Self::Opus(why) => write!(f, "invalid Opus data: {why}"),
            Self::Empty => f.write_str("no audio packets"),
        }
    }
}

impl std::error::Error for RemuxError {}

/// Rewraps a WebM/Opus file as Ogg/Opus without touching the audio packets.
///
/// Voice notes are a few hundred kilobytes at most, so the whole file is held in memory.
// The send path that calls this (the voice attribute slice) is not merged yet; until it is, the
// function is live only in tests.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn webm_opus_to_ogg(input: &[u8]) -> Result<Vec<u8>, RemuxError> {
    let parsed = parse(input)?;
    let track = parsed.opus_track()?;
    let number = track
        .number
        .ok_or(RemuxError::Track("track has no number"))?;
    let head = opus_head(track)?;
    let pre_skip = u16::from_le_bytes([head[10], head[11]]);
    if parsed.packets.is_empty() {
        return Err(RemuxError::Empty);
    }

    let mut granules = Vec::with_capacity(parsed.packets.len());
    let mut position = u64::from(pre_skip);
    for packet in &parsed.packets {
        if packet.track != number {
            return Err(RemuxError::Block(
                "block belongs to a track that is not the Opus track",
            ));
        }
        let samples = samples_in_packet(packet.data)?;
        position = position.checked_add(samples).ok_or(RemuxError::Opus(
            "packet duration overflows the granule counter",
        ))?;
        granules.push(position);
    }

    let mut out = OggWriter::new();
    out.page(0x02, 0, &[&head])?;
    out.page(0x00, 0, &[&opus_tags()])?;
    out.audio_pages(&parsed.packets, &granules)?;
    Ok(out.finish())
}

// ---------------------------------------------------------------------------------------------
// EBML reading
// ---------------------------------------------------------------------------------------------

/// Reads an element id. Ids keep their marker bit, which is what makes them distinguishable
/// from sizes, and are at most four bytes.
fn read_id(buf: &[u8], pos: usize) -> Result<(u32, usize), RemuxError> {
    let first = *buf.get(pos).ok_or(RemuxError::Truncated)?;
    if first == 0 {
        return Err(RemuxError::Ebml("element id starts with a zero byte"));
    }
    let len = first.leading_zeros() as usize + 1;
    if len > 4 {
        return Err(RemuxError::Ebml("element id is longer than four bytes"));
    }
    let bytes = buf.get(pos..pos + len).ok_or(RemuxError::Truncated)?;
    let mut id = 0u32;
    for b in bytes {
        id = (id << 8) | u32::from(*b);
    }
    Ok((id, len))
}

/// Reads the value of a variable-length integer without the marker bit.
///
/// Used for block track numbers, where the all-ones value is an ordinary number: only element
/// sizes reserve it to mean "unknown".
fn read_vint(buf: &[u8], pos: usize) -> Result<(u64, usize), RemuxError> {
    let first = *buf.get(pos).ok_or(RemuxError::Truncated)?;
    if first == 0 {
        return Err(RemuxError::Ebml("vint starts with a zero byte"));
    }
    let len = first.leading_zeros() as usize + 1;
    if len > 8 {
        return Err(RemuxError::Ebml("vint is longer than eight bytes"));
    }
    let bytes = buf.get(pos..pos + len).ok_or(RemuxError::Truncated)?;
    let mut value = u64::from(first) & (0xFFu64 >> len);
    for b in &bytes[1..] {
        value = (value << 8) | u64::from(*b);
    }
    Ok((value, len))
}

/// Reads a size vint. `None` is the reserved all-ones value: an element of unknown size.
fn read_size(buf: &[u8], pos: usize) -> Result<(Option<u64>, usize), RemuxError> {
    let (value, len) = read_vint(buf, pos)?;
    let unknown = value == (1u64 << (7 * len as u32)) - 1;
    Ok(((!unknown).then_some(value), len))
}

/// One element header: its id, its data extent and where the data starts.
struct Element {
    id: u32,
    data: usize,
    size: Option<u64>,
}

fn read_element(buf: &[u8], pos: usize) -> Result<Element, RemuxError> {
    let (id, id_len) = read_id(buf, pos)?;
    let (size, size_len) = read_size(buf, pos + id_len)?;
    Ok(Element {
        id,
        data: pos + id_len + size_len,
        size,
    })
}

/// End of a bounded element's data, clamped to `limit` (a parent's end or the buffer).
fn element_end(data: usize, size: Option<u64>, limit: usize) -> Result<usize, RemuxError> {
    let size = size.ok_or(RemuxError::Ebml("unexpected unknown-size element"))?;
    let size = usize::try_from(size).map_err(|_| RemuxError::Truncated)?;
    let end = data.checked_add(size).ok_or(RemuxError::Truncated)?;
    if end > limit {
        Err(RemuxError::Truncated)
    } else {
        Ok(end)
    }
}

fn read_uint(bytes: &[u8]) -> Result<u64, RemuxError> {
    if bytes.is_empty() || bytes.len() > 8 {
        return Err(RemuxError::Ebml("integer element has an unsupported width"));
    }
    let mut value = 0u64;
    for b in bytes {
        value = (value << 8) | u64::from(*b);
    }
    Ok(value)
}

fn is_level_1(id: u32) -> bool {
    id == ID_SEGMENT || LEVEL_1_SIBLINGS.contains(&id)
}

/// One `TrackEntry` as far as the remux cares about it.
#[derive(Default)]
struct Track<'a> {
    number: Option<u64>,
    kind: Option<u64>,
    codec_id: Option<&'a [u8]>,
    codec_private: Option<&'a [u8]>,
    channels: Option<u64>,
}

struct Packet<'a> {
    track: u64,
    data: &'a [u8],
}

struct Parsed<'a> {
    tracks: Vec<Track<'a>>,
    packets: Vec<Packet<'a>>,
    /// Number of `SimpleBlock`/`Block` elements seen, independent of lacing. Only the tests
    /// compare it with the packet count; the remux itself works on packets.
    #[cfg(test)]
    blocks: usize,
    /// Number of `BlockGroup` elements seen; only the tests use it to prove the fixture covers
    /// the frame form `MediaRecorder` does not write.
    #[cfg(test)]
    block_groups: usize,
}

impl Parsed<'_> {
    fn opus_track(&self) -> Result<&Track<'_>, RemuxError> {
        match self.tracks.as_slice() {
            [] => Err(RemuxError::NoOpusTrack),
            [track] => {
                if track.kind != Some(2) {
                    return Err(RemuxError::Track("the only track is not audio"));
                }
                if track.codec_id != Some(b"A_OPUS") {
                    return Err(RemuxError::Track("the only audio track is not Opus"));
                }
                Ok(track)
            }
            _ => Err(RemuxError::Track("more than one track")),
        }
    }
}

struct Parser<'a> {
    buf: &'a [u8],
    pos: usize,
    tracks: Vec<Track<'a>>,
    building: Track<'a>,
    packets: Vec<Packet<'a>>,
    #[cfg(test)]
    blocks: usize,
    #[cfg(test)]
    block_groups: usize,
}

fn parse(input: &[u8]) -> Result<Parsed<'_>, RemuxError> {
    let mut parser = Parser {
        buf: input,
        pos: 0,
        tracks: Vec::new(),
        building: Track::default(),
        packets: Vec::new(),
        #[cfg(test)]
        blocks: 0,
        #[cfg(test)]
        block_groups: 0,
    };
    parser.document()?;
    Ok(Parsed {
        tracks: parser.tracks,
        packets: parser.packets,
        #[cfg(test)]
        blocks: parser.blocks,
        #[cfg(test)]
        block_groups: parser.block_groups,
    })
}

impl<'a> Parser<'a> {
    fn document(&mut self) -> Result<(), RemuxError> {
        let mut segment = false;
        while self.pos < self.buf.len() {
            let element = read_element(self.buf, self.pos)?;
            match element.id {
                ID_EBML => {
                    let end = element_end(element.data, element.size, self.buf.len())?;
                    self.pos = end;
                }
                ID_SEGMENT => {
                    segment = true;
                    match element.size {
                        Some(_) => {
                            let end = element_end(element.data, element.size, self.buf.len())?;
                            self.pos = element.data;
                            self.segment(end, false)?;
                            self.pos = end;
                        }
                        None => {
                            self.pos = element.data;
                            self.segment(self.buf.len(), true)?;
                        }
                    }
                }
                _ => {
                    return Err(RemuxError::Ebml(
                        "top-level element is neither the EBML header nor a Segment",
                    ));
                }
            }
        }
        if segment {
            Ok(())
        } else {
            Err(RemuxError::Ebml("no Segment element"))
        }
    }

    /// Walks a segment's children. `unbounded` marks an unknown-size segment, which ends where
    /// an element that is not a segment child begins.
    fn segment(&mut self, end: usize, unbounded: bool) -> Result<(), RemuxError> {
        while self.pos < end {
            let element = read_element(self.buf, self.pos)?;
            if unbounded && !segment_child(element.id) {
                break;
            }
            match element.id {
                ID_INFO => {
                    let end = element_end(element.data, element.size, end)?;
                    self.pos = end;
                }
                ID_TRACKS => {
                    let end = element_end(element.data, element.size, end)?;
                    self.pos = element.data;
                    self.tracks(end)?;
                    self.pos = end;
                }
                ID_CLUSTER => match element.size {
                    Some(_) => {
                        let cluster_end = element_end(element.data, element.size, end)?;
                        self.pos = element.data;
                        self.cluster(cluster_end, false)?;
                        self.pos = cluster_end;
                    }
                    None => {
                        self.pos = element.data;
                        self.cluster(end, true)?;
                    }
                },
                _ => {
                    self.pos = element_end(element.data, element.size, end)?;
                }
            }
        }
        Ok(())
    }

    fn tracks(&mut self, end: usize) -> Result<(), RemuxError> {
        while self.pos < end {
            let element = read_element(self.buf, self.pos)?;
            match element.id {
                ID_TRACK_ENTRY => {
                    let entry_end = element_end(element.data, element.size, end)?;
                    self.building = Track::default();
                    self.pos = element.data;
                    self.track_entry(entry_end)?;
                    self.tracks.push(std::mem::take(&mut self.building));
                    self.pos = entry_end;
                }
                _ => {
                    self.pos = element_end(element.data, element.size, end)?;
                }
            }
        }
        Ok(())
    }

    fn track_entry(&mut self, end: usize) -> Result<(), RemuxError> {
        while self.pos < end {
            let element = read_element(self.buf, self.pos)?;
            let data_end = element_end(element.data, element.size, end)?;
            let data = self.buf.get(element.data..data_end).unwrap_or(&[]);
            match element.id {
                ID_TRACK_NUMBER => self.building.number = Some(read_uint(data)?),
                ID_TRACK_TYPE => self.building.kind = Some(read_uint(data)?),
                ID_CODEC_ID => self.building.codec_id = Some(data),
                ID_CODEC_PRIVATE => self.building.codec_private = Some(data),
                ID_AUDIO => {
                    self.pos = element.data;
                    self.audio(data_end)?;
                }
                _ => {}
            }
            self.pos = data_end;
        }
        Ok(())
    }

    fn audio(&mut self, end: usize) -> Result<(), RemuxError> {
        while self.pos < end {
            let element = read_element(self.buf, self.pos)?;
            let data_end = element_end(element.data, element.size, end)?;
            if element.id == ID_CHANNELS {
                let data = self.buf.get(element.data..data_end).unwrap_or(&[]);
                self.building.channels = Some(read_uint(data)?);
            }
            self.pos = data_end;
        }
        Ok(())
    }

    /// Walks a cluster's children. `unbounded` marks an unknown-size cluster, which ends where
    /// the next level-1 element begins.
    fn cluster(&mut self, end: usize, unbounded: bool) -> Result<(), RemuxError> {
        while self.pos < end {
            let element = read_element(self.buf, self.pos)?;
            if unbounded && is_level_1(element.id) {
                break;
            }
            match element.id {
                ID_SIMPLE_BLOCK => {
                    let data_end = element_end(element.data, element.size, end)?;
                    let data = self.buf.get(element.data..data_end).unwrap_or(&[]);
                    self.block(data)?;
                    self.pos = data_end;
                }
                ID_BLOCK_GROUP => {
                    let group_end = element_end(element.data, element.size, end)?;
                    self.pos = element.data;
                    self.block_group(group_end)?;
                    #[cfg(test)]
                    {
                        self.block_groups += 1;
                    }
                    self.pos = group_end;
                }
                _ => {
                    self.pos = element_end(element.data, element.size, end)?;
                }
            }
        }
        Ok(())
    }

    fn block_group(&mut self, end: usize) -> Result<(), RemuxError> {
        while self.pos < end {
            let element = read_element(self.buf, self.pos)?;
            let data_end = element_end(element.data, element.size, end)?;
            if element.id == ID_BLOCK {
                let data = self.buf.get(element.data..data_end).unwrap_or(&[]);
                self.block(data)?;
            }
            self.pos = data_end;
        }
        Ok(())
    }

    /// Splits one block into its frames and records each as an Opus packet.
    fn block(&mut self, data: &'a [u8]) -> Result<(), RemuxError> {
        let (track, track_len) = read_vint(data, 0)?;
        let body = data
            .get(track_len..)
            .ok_or(RemuxError::Block("block ends before its flags"))?;
        if body.len() < 3 {
            return Err(RemuxError::Block(
                "block is too short for a timecode and flags",
            ));
        }
        let flags = body[2];
        for frame in frames(&body[3..], flags)? {
            self.packets.push(Packet { track, data: frame });
        }
        #[cfg(test)]
        {
            self.blocks += 1;
        }
        Ok(())
    }
}

fn segment_child(id: u32) -> bool {
    is_level_1(id) || id == 0xEC /* Void */ || id == 0xBF /* CRC-32 */
}

/// Splits a block's payload into frames according to its lacing bits.
fn frames(data: &[u8], flags: u8) -> Result<Vec<&[u8]>, RemuxError> {
    let frames = match flags & 0x06 {
        0x00 => vec![data],
        0x02 => xiph(data)?,
        0x04 => fixed(data)?,
        _ => ebml_lacing(data)?,
    };
    if frames.iter().any(|frame| frame.is_empty()) {
        return Err(RemuxError::Block("block contains an empty frame"));
    }
    Ok(frames)
}

fn frame_count(data: &[u8]) -> Result<usize, RemuxError> {
    match data.first() {
        Some(&0) | None => Err(RemuxError::Block("laced block has no frame count")),
        Some(&count) => Ok(usize::from(count)),
    }
}

fn xiph(data: &[u8]) -> Result<Vec<&[u8]>, RemuxError> {
    let count = frame_count(data)?;
    let mut pos = 1;
    let mut sizes = Vec::with_capacity(count - 1);
    for _ in 1..count {
        let mut size = 0usize;
        loop {
            let byte = *data
                .get(pos)
                .ok_or(RemuxError::Block("laced block ends inside its size table"))?;
            pos += 1;
            size += usize::from(byte);
            if byte != 255 {
                break;
            }
        }
        sizes.push(size);
    }
    split_frames(data, pos, &sizes)
}

fn fixed(data: &[u8]) -> Result<Vec<&[u8]>, RemuxError> {
    let count = frame_count(data)?;
    let body = &data[1..];
    if body.is_empty() || !body.len().is_multiple_of(count) {
        return Err(RemuxError::Block(
            "fixed-size lacing does not divide the block",
        ));
    }
    let size = body.len() / count;
    Ok((0..count)
        .map(|i| &body[i * size..(i + 1) * size])
        .collect())
}

fn ebml_lacing(data: &[u8]) -> Result<Vec<&[u8]>, RemuxError> {
    let count = frame_count(data)?;
    let mut pos = 1;
    let mut sizes = Vec::with_capacity(count - 1);
    let mut previous: i64 = 0;
    let mut first = true;
    for _ in 1..count {
        let (raw, len) = read_vint(data, pos)?;
        pos += len;
        let size = if first {
            first = false;
            i64::try_from(raw).map_err(|_| RemuxError::Block("laced frame size is too large"))?
        } else {
            // Sizes after the first are signed offsets from the one before.
            let bias = (1i64 << (7 * len as u32 - 1)) - 1;
            let delta = i64::try_from(raw)
                .map_err(|_| RemuxError::Block("laced frame size is too large"))?
                - bias;
            previous + delta
        };
        if size < 0 {
            return Err(RemuxError::Block("laced frame size is negative"));
        }
        let size = usize::try_from(size)
            .map_err(|_| RemuxError::Block("laced frame size is too large"))?;
        sizes.push(size);
        previous = size as i64;
    }
    split_frames(data, pos, &sizes)
}

fn split_frames<'a>(
    data: &'a [u8],
    start: usize,
    sizes: &[usize],
) -> Result<Vec<&'a [u8]>, RemuxError> {
    let mut frames = Vec::with_capacity(sizes.len() + 1);
    let mut pos = start;
    for size in sizes {
        let end = pos
            .checked_add(*size)
            .filter(|end| *end <= data.len())
            .ok_or(RemuxError::Block("laced frame runs past the block"))?;
        frames.push(&data[pos..end]);
        pos = end;
    }
    if pos >= data.len() {
        return Err(RemuxError::Block("laced block has no final frame"));
    }
    frames.push(&data[pos..]);
    Ok(frames)
}

// ---------------------------------------------------------------------------------------------
// Opus
// ---------------------------------------------------------------------------------------------

/// The track's `CodecPrivate`, or an OpusHead synthesized from the track (Mono/Stereo only;
/// Opus mapping family 0 cannot describe more).
fn opus_head(track: &Track<'_>) -> Result<Vec<u8>, RemuxError> {
    if let Some(private) = track.codec_private {
        if private.len() < 19 || &private[..8] != b"OpusHead" {
            return Err(RemuxError::Opus("CodecPrivate is not an OpusHead"));
        }
        if private[8] != 1 {
            return Err(RemuxError::Opus("unsupported OpusHead version"));
        }
        if private[9] == 0 {
            return Err(RemuxError::Opus("OpusHead declares no channels"));
        }
        if private[18] != 0 {
            return Err(RemuxError::Opus(
                "OpusHead uses a multichannel mapping family, which a single Ogg stream cannot describe",
            ));
        }
        return Ok(private.to_vec());
    }
    let channels = match track.channels {
        Some(1) => 1u8,
        Some(2) => 2u8,
        _ => {
            return Err(RemuxError::Opus(
                "CodecPrivate is absent and the channel count is not mono or stereo",
            ));
        }
    };
    let mut head = Vec::with_capacity(19);
    head.extend_from_slice(b"OpusHead");
    head.push(1); // version
    head.push(channels);
    head.extend_from_slice(&0u16.to_le_bytes()); // pre-skip
    head.extend_from_slice(&48_000u32.to_le_bytes()); // input sample rate
    head.extend_from_slice(&0i16.to_le_bytes()); // output gain
    head.push(0); // mapping family
    Ok(head)
}

/// An OpusTags page with this library as the vendor and no comments.
fn opus_tags() -> Vec<u8> {
    const VENDOR: &[u8] = b"Alloy";
    let mut tags = Vec::with_capacity(8 + 4 + VENDOR.len() + 4);
    tags.extend_from_slice(b"OpusTags");
    tags.extend_from_slice(&(VENDOR.len() as u32).to_le_bytes());
    tags.extend_from_slice(VENDOR);
    tags.extend_from_slice(&0u32.to_le_bytes());
    tags
}

/// Decoded samples at 48 kHz for one Opus packet, from its TOC byte alone.
fn samples_in_packet(packet: &[u8]) -> Result<u64, RemuxError> {
    let toc = *packet
        .first()
        .ok_or(RemuxError::Opus("empty Opus packet"))?;
    let config = toc >> 3;
    let code = toc & 0x03;
    // Frame duration in tenths of a millisecond; 48000 Hz makes every value a whole number
    // of samples (2.5 ms → 120, 60 ms → 2880).
    let tenths = match config {
        0..=11 => [100u64, 200, 400, 600][usize::from(config & 3)],
        12..=15 => [100, 200][usize::from(config & 1)],
        _ => [25, 50, 100, 200][usize::from(config & 3)],
    };
    let count = match code {
        0 => 1u64,
        1 | 2 => 2,
        _ => {
            let second = *packet
                .get(1)
                .ok_or(RemuxError::Opus("truncated Opus TOC"))?;
            u64::from(second & 0x3F)
        }
    };
    if count == 0 || count > 48 {
        return Err(RemuxError::Opus(
            "Opus packet declares an invalid frame count",
        ));
    }
    let samples = tenths * 48 / 10 * count;
    Ok(samples)
}

// ---------------------------------------------------------------------------------------------
// Ogg writing
// ---------------------------------------------------------------------------------------------

const OGG_CRC_POLY: u32 = 0x04C1_1DB7;
/// Ogg's CRC-32 is the unreflected polynomial, MSB-first, with no final xor.
const OGG_CRC_TABLE: [u32; 256] = crc_table();

const fn crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut index = 0;
    while index < 256 {
        let mut remainder = (index as u32) << 24;
        let mut bit = 0;
        while bit < 8 {
            remainder = if remainder & 0x8000_0000 != 0 {
                (remainder << 1) ^ OGG_CRC_POLY
            } else {
                remainder << 1
            };
            bit += 1;
        }
        table[index] = remainder;
        index += 1;
    }
    table
}

fn ogg_crc(bytes: &[u8]) -> u32 {
    let mut crc = 0u32;
    for byte in bytes {
        let index = ((crc >> 24) as u8 ^ byte) as usize;
        crc = (crc << 8) ^ OGG_CRC_TABLE[index];
    }
    crc
}

/// One logical stream. The serial number only has to be stable within the file.
struct OggWriter {
    out: Vec<u8>,
    serial: u32,
    sequence: u32,
}

impl OggWriter {
    fn new() -> Self {
        Self {
            out: Vec::new(),
            serial: 0x414C_4C59,
            sequence: 0,
        }
    }

    fn finish(self) -> Vec<u8> {
        self.out
    }

    /// Appends one page holding `packets` whole (no packet is ever split across pages, so the
    /// continuation flag is never set).
    fn page(&mut self, flags: u8, granule: u64, packets: &[&[u8]]) -> Result<(), RemuxError> {
        let mut lacing = Vec::with_capacity(packets.len());
        for packet in packets {
            let mut remaining = packet.len();
            loop {
                let take = remaining.min(255);
                lacing.push(take as u8);
                remaining -= take;
                if take < 255 {
                    break;
                }
            }
        }
        if lacing.is_empty() || lacing.len() > 255 {
            return Err(RemuxError::Opus(
                "page would need more than 255 lacing values",
            ));
        }

        let start = self.out.len();
        self.out.extend_from_slice(b"OggS");
        self.out.push(0); // stream structure version
        self.out.push(flags);
        self.out.extend_from_slice(&granule.to_le_bytes());
        self.out.extend_from_slice(&self.serial.to_le_bytes());
        self.out.extend_from_slice(&self.sequence.to_le_bytes());
        self.out.extend_from_slice(&[0, 0, 0, 0]); // CRC placeholder
        self.out.push(lacing.len() as u8);
        self.out.extend_from_slice(&lacing);
        for packet in packets {
            self.out.extend_from_slice(packet);
        }

        // The checksum covers the finished page with its own four CRC bytes zeroed.
        let crc = ogg_crc(&self.out[start..]);
        self.out[start + 22..start + 26].copy_from_slice(&crc.to_le_bytes());
        self.sequence = self.sequence.wrapping_add(1);
        Ok(())
    }

    /// Packs audio packets into pages of at most 255 lacing values, flagging the last page as
    /// end-of-stream.
    fn audio_pages(&mut self, packets: &[Packet<'_>], granules: &[u64]) -> Result<(), RemuxError> {
        let mut start = 0;
        while start < packets.len() {
            let mut end = start;
            let mut lacing = 0usize;
            while end < packets.len() {
                let needed = packets[end].data.len() / 255 + 1;
                if lacing + needed > 255 {
                    break;
                }
                lacing += needed;
                end += 1;
            }
            if end == start {
                return Err(RemuxError::Opus(
                    "audio packet is too large for one Ogg page",
                ));
            }
            let flags = if end == packets.len() { 0x04 } else { 0x00 };
            let bodies: Vec<&[u8]> = packets[start..end]
                .iter()
                .map(|packet| packet.data)
                .collect();
            self.page(flags, granules[end - 1], &bodies)?;
            start = end;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEEKABLE: &[u8] = include_bytes!("../tests/fixtures/voice-seek.webm");
    const LIVE: &[u8] = include_bytes!("../tests/fixtures/voice-live.webm");

    struct Page<'a> {
        flags: u8,
        granule: u64,
        lacing: &'a [u8],
        body: &'a [u8],
    }

    /// Splits an Ogg stream into pages, verifying each page's CRC.
    fn pages(stream: &[u8]) -> Vec<Page<'_>> {
        let mut pages = Vec::new();
        let mut pos = 0;
        while pos < stream.len() {
            assert_eq!(&stream[pos..pos + 4], b"OggS", "page magic at {pos}");
            assert_eq!(stream[pos + 4], 0, "stream structure version");
            let flags = stream[pos + 5];
            let granule = u64::from_le_bytes(stream[pos + 6..pos + 14].try_into().unwrap());
            let crc = u32::from_le_bytes(stream[pos + 22..pos + 26].try_into().unwrap());
            let segments = usize::from(stream[pos + 26]);
            let table = &stream[pos + 27..pos + 27 + segments];
            let body_start = pos + 27 + segments;
            let body_len: usize = table.iter().map(|&n| usize::from(n)).sum();
            let mut check = stream[pos..body_start + body_len].to_vec();
            check[22..26].fill(0);
            assert_eq!(ogg_crc(&check), crc, "page CRC at {pos}");
            pages.push(Page {
                flags,
                granule,
                lacing: table,
                body: &stream[body_start..body_start + body_len],
            });
            pos = body_start + body_len;
        }
        pages
    }

    /// ffmpeg's `-c:a copy` Ogg remux of `voice-seek.webm`: page CRCs are libogg's, so reading
    /// this file through `pages` pins the CRC implementation to an outside producer.
    const EXTERNAL_OGG: &[u8] = include_bytes!("../tests/fixtures/ffmpeg-remux.ogg");

    #[test]
    fn ogg_crc_matches_values_computed_outside_this_crate() {
        // A literal page — "OggS", version 0, BOS, granule 0, serial 0x414C4C59, sequence 0,
        // a zero CRC field, one lacing value of 3, body "All" — whose CRC is 0xAC8A9391 per a
        // bit-by-bit implementation of poly 0x04C11DB7 written independently of this module.
        // A reflected variant yields 0x898A8AAC here, so this fails on that mutant.
        let mut page: Vec<u8> = Vec::new();
        page.extend_from_slice(b"OggS");
        page.extend_from_slice(&[0, 0x02]);
        page.extend_from_slice(&0u64.to_le_bytes());
        page.extend_from_slice(&0x414C_4C59u32.to_le_bytes());
        page.extend_from_slice(&0u32.to_le_bytes());
        page.extend_from_slice(&[0, 0, 0, 0]);
        page.push(1);
        page.push(3);
        page.extend_from_slice(b"All");
        assert_eq!(&page[..4], b"OggS");
        assert_eq!(page.len(), 31);
        assert_eq!(ogg_crc(&page), 0xAC8A_9391);
        assert_eq!(ogg_crc(b""), 0);

        // And the real thing: every page of an ffmpeg-produced Ogg must verify.
        let external = pages(EXTERNAL_OGG);
        assert!(external.len() >= 3, "external fixture has audio pages");
        assert_eq!(external[0].body, opus_head_bytes(1, 312).as_slice());
    }

    fn packet_count(pages: &[Page<'_>]) -> usize {
        pages[2..]
            .iter()
            .map(|page| page.lacing.iter().filter(|&&n| n < 255).count())
            .sum()
    }

    fn check_fixture(input: &[u8]) -> usize {
        let parsed = parse(input).expect("fixture parses");
        let track = parsed.opus_track().expect("exactly one Opus track");
        let head = opus_head(track).unwrap();
        let pre_skip = u64::from(u16::from_le_bytes([head[10], head[11]]));
        assert_eq!(
            parsed.blocks,
            parsed.packets.len(),
            "fixtures use no lacing"
        );

        let ogg = webm_opus_to_ogg(input).expect("remux succeeds");
        let pages = pages(&ogg);

        assert_eq!(pages[0].flags & 0x02, 0x02, "first page is BOS");
        assert_eq!(pages[0].body, head.as_slice(), "page one is OpusHead");
        assert!(
            pages[1].body.starts_with(b"OpusTags"),
            "page two is OpusTags"
        );

        assert_eq!(packet_count(&pages), parsed.blocks, "one packet per block");

        let audio = &pages[2..];
        assert!(!audio.is_empty(), "at least one audio page");
        let mut last = 0;
        for page in audio {
            assert!(page.granule > last, "granules strictly increase");
            last = page.granule;
        }
        // Both fixtures are 1.52 s of 20 ms Opus frames: 76 packets of 960 samples. The expected
        // granule is a literal so a broken `samples_in_packet` cannot satisfy this assertion.
        assert_eq!(parsed.packets.len(), 76, "fixture packet count");
        assert_eq!(pre_skip, 312, "fixture pre-skip");
        assert_eq!(
            last,
            pre_skip + 76 * 960,
            "final granule covers pre-skip plus every sample"
        );
        assert_eq!(audio.last().unwrap().flags & 0x04, 0x04, "last page is EOS");
        parsed.packets.len()
    }

    #[test]
    fn seekable_webm_remuxes_to_ogg_opus() {
        assert!(check_fixture(SEEKABLE) > 0);
    }

    #[test]
    fn live_webm_with_unknown_size_segment_remuxes() {
        // ffmpeg's `-live 1` writes the Segment with unknown size; the fixture's clusters were
        // rewritten to unknown size as well, which is what MediaRecorder streams live.
        assert!(check_fixture(LIVE) > 0);
    }

    /// Whether `input` contains `id` immediately followed by the eight-byte unknown-size vint,
    /// which is how `MediaRecorder` marks what it is still writing.
    fn has_unknown_size(input: &[u8], id: u32) -> bool {
        let id = id.to_be_bytes();
        let marker = [0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
        input
            .windows(id.len() + marker.len())
            .any(|window| window.starts_with(&id) && window[id.len()..] == marker)
    }

    #[test]
    fn the_live_fixture_really_has_unknown_size_elements() {
        assert!(
            has_unknown_size(LIVE, ID_SEGMENT),
            "live segment is unbounded"
        );
        assert!(
            has_unknown_size(LIVE, ID_CLUSTER),
            "live clusters are unbounded"
        );
        assert!(
            !has_unknown_size(SEEKABLE, ID_SEGMENT),
            "seekable segment is bounded"
        );
    }

    #[test]
    fn the_live_fixture_has_a_block_group() {
        let parsed = parse(LIVE).unwrap();
        assert!(parsed.block_groups > 0, "live fixture covers BlockGroup");
    }

    #[test]
    fn truncated_input_is_an_error() {
        for input in [SEEKABLE, LIVE] {
            assert!(webm_opus_to_ogg(&input[..input.len() - 1]).is_err());
            assert!(webm_opus_to_ogg(&input[..input.len() / 2]).is_err());
        }
    }

    #[test]
    fn non_ebml_input_is_an_error() {
        assert_eq!(
            webm_opus_to_ogg(b""),
            Err(RemuxError::Ebml("no Segment element"))
        );
        assert!(matches!(
            webm_opus_to_ogg(b"this is not webm at all"),
            Err(RemuxError::Ebml(_))
        ));
    }

    #[test]
    fn corrupted_bytes_never_panic() {
        // Deterministic sweep: flip one byte at every 29th offset, then run the remux. Every
        // outcome is allowed except a panic (an index out of range would abort the test).
        for input in [SEEKABLE, LIVE] {
            for offset in (0..input.len()).step_by(29) {
                let mut corrupt = input.to_vec();
                corrupt[offset] ^= 0xA5;
                let _ = webm_opus_to_ogg(&corrupt);
            }
        }
    }

    #[test]
    fn every_prefix_errors_or_remuxes_without_panicking() {
        for input in [SEEKABLE, LIVE] {
            for len in (0..input.len()).step_by(37) {
                let _ = webm_opus_to_ogg(&input[..len]);
            }
        }
    }

    /// Minimal EBML writer for tests: `<id><size><data>` with a one- to four-byte size vint.
    fn element(id: u32, data: &[u8]) -> Vec<u8> {
        let mut out: Vec<u8> = id
            .to_be_bytes()
            .iter()
            .copied()
            .skip_while(|b| *b == 0)
            .collect();
        let len = if data.len() < 0x7F {
            1
        } else if data.len() < 0x3FFF {
            2
        } else {
            4
        };
        let value = data.len() as u64 | (1u64 << (7 * len));
        out.extend_from_slice(&value.to_be_bytes()[8 - len..]);
        out.extend_from_slice(data);
        out
    }

    fn block(track: u8, payload: &[u8]) -> Vec<u8> {
        let mut block = vec![0x80 | track, 0, 0, 0x80];
        block.extend_from_slice(payload);
        element(0xA3, &block)
    }

    fn track_entry(kind: u8, codec: &[u8], private: Option<&[u8]>, channels: u8) -> Vec<u8> {
        let mut entry = element(0xD7, &[1]);
        entry.extend(element(0x83, &[kind]));
        entry.extend(element(0x86, codec));
        if let Some(private) = private {
            entry.extend(element(0x63A2, private));
        }
        let mut audio = element(0x9F, &[channels]);
        audio.extend(element(0xB5, &8f64.to_le_bytes()));
        entry.extend(element(0xE1, &audio));
        element(0xAE, &entry)
    }

    fn webm(tracks: &[Vec<u8>], blocks: &[Vec<u8>]) -> Vec<u8> {
        let mut tracks_data = Vec::new();
        for track in tracks {
            tracks_data.extend_from_slice(track);
        }
        let mut cluster = element(0xE7, &[0]);
        for block in blocks {
            cluster.extend_from_slice(block);
        }
        let mut segment = element(0x1549A966, &element(0x2AD7B1, &1_000_000u32.to_be_bytes()));
        segment.extend(element(0x1654AE6B, &tracks_data));
        segment.extend(element(0x1F43B675, &cluster));
        let mut out = element(0x1A45DFA3, &element(0x4282, b"webm"));
        out.extend(element(0x18538067, &segment));
        out
    }

    fn opus_head_bytes(channels: u8, pre_skip: u16) -> Vec<u8> {
        let mut head = b"OpusHead".to_vec();
        head.push(1);
        head.push(channels);
        head.extend_from_slice(&pre_skip.to_le_bytes());
        head.extend_from_slice(&48_000u32.to_le_bytes());
        head.extend_from_slice(&0i16.to_le_bytes());
        head.push(0);
        head
    }

    #[test]
    fn a_webm_without_a_codec_private_gets_a_synthesized_head() {
        let input = webm(
            &[track_entry(2, b"A_OPUS", None, 1)],
            &[block(1, &[0x78, 0x01, 0xAA])],
        );
        let ogg = webm_opus_to_ogg(&input).unwrap();
        assert_eq!(pages(&ogg)[0].body, opus_head_bytes(1, 0).as_slice());
    }

    #[test]
    fn a_multichannel_mapping_head_is_an_error() {
        // Mapping family 1 (Vorbis channel layout) cannot be described by a single Ogg stream,
        // so the remux refuses it instead of writing a head the reader would misparse.
        let mut head = opus_head_bytes(6, 312);
        head[18] = 1;
        head.extend_from_slice(&0u8.to_le_bytes()); // stream count
        head.extend_from_slice(&0u8.to_le_bytes()); // coupled count
        head.extend_from_slice(&[0; 6]); // channel mapping
        let input = webm(
            &[track_entry(2, b"A_OPUS", Some(&head), 6)],
            &[block(1, &[0x78, 0x01, 0xAA])],
        );
        assert!(matches!(
            webm_opus_to_ogg(&input),
            Err(RemuxError::Opus(message)) if message.contains("mapping family")
        ));
    }

    #[test]
    fn a_track_that_is_not_opus_is_an_error() {
        let input = webm(
            &[track_entry(2, b"A_VORBIS", None, 2)],
            &[block(1, &[0x78, 0x01, 0xAA])],
        );
        assert_eq!(
            webm_opus_to_ogg(&input),
            Err(RemuxError::Track("the only audio track is not Opus"))
        );
    }

    #[test]
    fn a_video_only_file_is_an_error() {
        let input = webm(
            &[track_entry(1, b"V_VP9", None, 0)],
            &[block(1, &[0x78, 0x01, 0xAA])],
        );
        assert_eq!(
            webm_opus_to_ogg(&input),
            Err(RemuxError::Track("the only track is not audio"))
        );
    }

    #[test]
    fn more_than_one_track_is_an_error() {
        let input = webm(
            &[
                track_entry(2, b"A_OPUS", None, 1),
                track_entry(2, b"A_OPUS", None, 1),
            ],
            &[block(1, &[0x78, 0x01, 0xAA])],
        );
        assert_eq!(
            webm_opus_to_ogg(&input),
            Err(RemuxError::Track("more than one track"))
        );
    }

    #[test]
    fn a_file_without_packets_is_an_error() {
        let input = webm(&[track_entry(2, b"A_OPUS", None, 1)], &[]);
        assert_eq!(webm_opus_to_ogg(&input), Err(RemuxError::Empty));
    }

    #[test]
    fn long_packets_get_multiple_lacing_values() {
        let packet = vec![0x78u8; 600];
        let input = webm(&[track_entry(2, b"A_OPUS", None, 1)], &[block(1, &packet)]);
        let ogg = webm_opus_to_ogg(&input).unwrap();
        let pages = pages(&ogg);
        // 600 bytes = 255 + 255 + 90: three lacing values, one packet.
        assert_eq!(pages[2].lacing, &[255, 255, 90]);
        assert_eq!(pages[2].body, packet.as_slice());
    }

    #[test]
    fn toc_durations_map_to_concrete_sample_counts() {
        // Concrete TOC → samples values, worked out from RFC 6716 §3.1 Table 2 rather than from
        // this module: config 15 (hybrid FB 20 ms) with code 0 → one 20 ms frame → 960 samples
        // at 48 kHz; config 3 (SILK NB 60 ms) with code 0 → 2880; config 16 (CELT NB 2.5 ms)
        // with code 0 → 120; config 16 with code 1 → two frames → 240; config 16 with code 3
        // and a second byte of 0x03 → three frames → 360.
        assert_eq!(samples_in_packet(&[0x78, 0x00, 0x00]).unwrap(), 960);
        assert_eq!(samples_in_packet(&[0x18, 0x00]).unwrap(), 2880);
        assert_eq!(samples_in_packet(&[0x80, 0x00]).unwrap(), 120);
        assert_eq!(samples_in_packet(&[0x81, 0x00]).unwrap(), 240);
        assert_eq!(samples_in_packet(&[0x83, 0x03, 0x00]).unwrap(), 360);
        assert_eq!(
            samples_in_packet(&[]),
            Err(RemuxError::Opus("empty Opus packet"))
        );
    }

    #[test]
    fn a_long_note_spans_several_audio_pages() {
        // 400 packets of 20 ms — over eight seconds — is longer than one page can lace
        // (255 values), so this is the ordinary case for a real voice note.
        let packet: Vec<u8> = {
            let mut packet = vec![0x78];
            packet.extend(std::iter::repeat_n(0x42u8, 40));
            packet
        };
        let blocks: Vec<Vec<u8>> = (0..400).map(|_| block(1, &packet)).collect();
        let input = webm(&[track_entry(2, b"A_OPUS", None, 1)], &blocks);
        let ogg = webm_opus_to_ogg(&input).unwrap();
        let pages = pages(&ogg);
        let audio = &pages[2..];
        assert!(audio.len() >= 2, "a long note needs more than one page");
        for page in audio {
            assert!(
                page.lacing.len() <= 255,
                "a page laces at most 255 segments"
            );
        }
        assert_eq!(packet_count(&pages), 400, "no packet is lost");
        assert_eq!(audio.last().unwrap().granule, 400 * 960);
        assert_eq!(audio[0].granule, 255 * 960);
        assert_eq!(audio[1].granule, 400 * 960);
        assert_eq!(
            audio.iter().filter(|page| page.flags & 0x04 != 0).count(),
            1,
            "only the last page ends the stream"
        );
        assert!(audio.last().unwrap().flags & 0x04 != 0);
    }

    #[test]
    fn lacing_splits_blocks_into_frames() {
        // No lacing: the flags say nothing, the payload is one frame.
        assert_eq!(frames(&[1, 2, 3], 0x80).unwrap(), vec![&[1, 2, 3][..]]);

        // Xiph lacing: a frame count, then n-1 sizes as 255-run terminals.
        assert_eq!(
            frames(&[2, 1, 0xAA, 0xBB], 0x02).unwrap(),
            vec![&[0xAA][..], &[0xBB][..]]
        );

        // Fixed lacing: one count, equal frames.
        assert_eq!(
            frames(&[2, 0xAA, 0xBB, 0xCC, 0xDD], 0x04).unwrap(),
            vec![&[0xAA, 0xBB][..], &[0xCC, 0xDD][..]]
        );

        // EBML lacing: the first size is absolute, the rest are signed offsets from it.
        // Two frames store one size; three store two, the second being the delta from the first.
        // Vint 0x81 is 1; vint 0xC0 is 64, i.e. 1 above the 63 bias, so the second size is 2.
        assert_eq!(
            frames(&[2, 0x81, 0xAA, 0xBB, 0xCC], 0x06).unwrap(),
            vec![&[0xAA][..], &[0xBB, 0xCC][..]]
        );
        assert_eq!(
            frames(&[3, 0x81, 0xC0, 0xAA, 0xBB, 0xCC, 0xDD], 0x06).unwrap(),
            vec![&[0xAA][..], &[0xBB, 0xCC][..], &[0xDD][..]]
        );
    }

    #[test]
    fn corrupt_opus_packet_is_an_error() {
        assert_eq!(
            samples_in_packet(&[]),
            Err(RemuxError::Opus("empty Opus packet"))
        );
        // Code 3 with a zero frame count is not a legal packet.
        assert!(samples_in_packet(&[0b0000_0011, 0]).is_err());
    }
}
