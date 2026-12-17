//! In-place compatibility fix for Windows playback of short, non-fragmented MP4s.
//! Never scan payloads for tags: mdat may contain arbitrary bytes.
use std::ops::Range;
type Span = Range<usize>;

pub(super) struct Timing {
    // For silent single-track clips Windows may expose the entire encoded preroll.
    pub window: Option<(i64, i64)>,
}

fn word(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?))
}

// Return absolute payload ranges. Limit work on malformed box forests.
fn boxes(b: &[u8], mut parent: Span, tag: &[u8; 4]) -> Option<Vec<Span>> {
    let mut found = vec![];
    for _ in 0..1024 {
        if parent.is_empty() {
            return Some(found);
        }
        let data = b.get(parent.clone())?;
        let (header, size) = match word(data, 0)? {
            0 => (8, data.len()),
            1 => (
                16,
                usize::try_from(u64::from_be_bytes(data.get(8..16)?.try_into().ok()?)).ok()?,
            ),
            n => (8, n as usize),
        };
        if size < header || size > data.len() {
            return None;
        }
        let end = parent.start + size;
        if &data[4..8] == tag {
            found.push(parent.start + header..end);
        }
        parent.start = end;
    }
    None
}
fn one(b: &[u8], parent: Span, tag: &[u8; 4]) -> Option<Span> {
    let [item]: [Span; 1] = boxes(b, parent, tag)?.try_into().ok()?;
    Some(item)
}
fn timescale(b: &[u8], span: Span) -> Option<i64> {
    let header = b.get(span)?;
    let scale = word(
        header,
        match header.first()? {
            0 => 12,
            1 => 20,
            _ => return None,
        },
    )?;
    (scale > 0).then_some(i64::from(scale))
}
fn entries(table: &[u8], version: u8) -> Option<&[u8]> {
    let n = word(table, 4)? as usize;
    let body = table.get(8..)?;
    (word(table, 0)? == (version as u32) << 24 && n > 0 && n <= 65536 && body.len() == 8 * n)
        .then_some(body)
}
fn samples(rows: &[u8]) -> Option<u32> {
    rows.as_chunks::<8>().0.iter().try_fold(0u32, |acc, row| {
        acc.checked_add(word(row, 0).filter(|&n| n != 0)?)
    })
}

// A download needs a media payload and a video track, regardless of whether
// the timing tables match the narrower playback workaround.
pub(crate) fn is_mp4_video(b: &[u8]) -> bool {
    let root = 0..b.len();
    if b.get(4..8) != Some(b"ftyp")
        || !boxes(b, root.clone(), b"mdat").is_some_and(|spans| spans.iter().any(|s| !s.is_empty()))
    {
        return false;
    }
    one(b, root, b"moov")
        .and_then(|m| boxes(b, m, b"trak"))
        .is_some_and(|tracks| {
            tracks.into_iter().any(|t| {
                one(b, t, b"mdia")
                    .and_then(|m| one(b, m, b"hdlr"))
                    .is_some_and(|h| b[h].get(8..12) == Some(b"vide"))
            })
        })
}

pub(super) fn normalize(b: &mut [u8]) -> Option<Timing> {
    let root = 0..b.len();
    let movie = one(b, root.clone(), b"moov")?;
    if boxes(b, root, b"mdat")?.is_empty() || !boxes(b, movie.clone(), b"mvex")?.is_empty() {
        return None;
    }
    let tracks = boxes(b, movie.clone(), b"trak")?;
    if tracks.len() > 2 {
        return None;
    }
    let mut video = None;
    for track in &tracks {
        let media = one(b, track.clone(), b"mdia")?;
        let handler = one(b, media.clone(), b"hdlr")?;
        let kind = b[handler].get(8..12)?;
        if kind == b"vide" {
            if video.is_some() {
                return None;
            }
            video = Some((track, media));
        } else if kind != b"soun" {
            return None;
        }
    }
    let (track, media) = video?;
    let table = one(b, one(b, media.clone(), b"minf")?, b"stbl")?;
    let ct = one(b, table.clone(), b"ctts")?;
    let rows = entries(&b[ct.clone()], 1)?;
    let st = one(b, table, b"stts")?;
    if samples(rows)? != samples(entries(&b[st], 0)?)? {
        return None;
    }
    let min = rows
        .as_chunks::<8>()
        .0
        .iter()
        .map(|r| i32::from_be_bytes(r[4..].try_into().unwrap()))
        .min()?;
    if min >= 0 {
        return None;
    }
    let unsigned_shift = min.checked_neg()?;
    let edit = one(b, one(b, track.clone(), b"edts")?, b"elst")?;
    let el = &b[edit.clone()];
    // Only one non-empty, normal-rate v0 edit. Empty edits use -1 as a sentinel.
    if el.len() != 20 || word(el, 0)? != 0 || word(el, 4)? != 1 || word(el, 16)? != 0x10000 {
        return None;
    }
    let original = i32::try_from(word(el, 12)?).ok()?;
    // With audio we cannot seek both tracks past video preroll. When video
    // starts at its first PTS, rebase signed offsets to zero instead. Windows
    // otherwise introduces a video delay equal to the unsigned shift.
    let shift = if tracks.len() == 1 {
        unsigned_shift
    } else {
        if original == 0 || word(rows, 4)? != original as u32 {
            return None;
        }
        min.checked_sub(original)?;
        -original
    };
    let start = original.checked_add(shift)?;
    let duration = word(el, 8)?;
    if duration == 0 {
        return None;
    }
    let media_scale = timescale(b, one(b, media, b"mdhd")?)?;
    let mvhd = one(b, movie, b"mvhd")?;
    let movie_scale = timescale(b, mvhd.clone())?;
    let window = (tracks.len() == 1).then_some((
        i64::from(start) * 10_000_000 / media_scale,
        i64::from(duration) * 10_000_000 / movie_scale,
    ));

    if window.is_some() {
        // MediaPlaybackItem subtracts StartTime from the declared duration even
        // when the movie header already excludes preroll. Expose the full span
        // in this private single-track copy and limit playback to the edit.
        let tkhd = one(b, track.clone(), b"tkhd")?;
        if b[mvhd.clone()].first() != Some(&0)
            || b[tkhd.clone()].first() != Some(&0)
            || word(&b[mvhd.clone()], 16)? != duration
            || word(&b[tkhd.clone()], 20)? != duration
        {
            return None;
        }
        let lead = i64::from(start).checked_mul(movie_scale)? / media_scale;
        let end = duration.checked_add(u32::try_from(lead).ok()?)?;
        b[mvhd.start + 16..mvhd.start + 20].copy_from_slice(&end.to_be_bytes());
        b[tkhd.start + 20..tkhd.start + 24].copy_from_slice(&end.to_be_bytes());
    }
    // PTS - media_time stays identical for every sample. No size or chunk offset changes.
    b[ct.start] = u8::from(shift < 0);
    for row in b[ct.start + 8..ct.end].as_chunks_mut::<8>().0 {
        let offset = i32::from_be_bytes(row[4..].try_into().unwrap());
        let adjusted = (i64::from(offset) + i64::from(shift)) as u32;
        row[4..].copy_from_slice(&adjusted.to_be_bytes());
    }
    b[edit.start + 12..edit.start + 16].copy_from_slice(&start.to_be_bytes());
    Some(Timing { window })
}
#[cfg(test)]
mod tests {
    use super::*;

    fn atom(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
        [
            ((body.len() + 8) as u32).to_be_bytes().as_slice(),
            tag,
            body,
        ]
        .concat()
    }
    fn words(data: &[i32]) -> Vec<u8> {
        data.iter().flat_map(|n| n.to_be_bytes()).collect()
    }
    fn fixture(version: i32, offset: i32, start: i32) -> Vec<u8> {
        let ct = atom(b"ctts", &words(&[version << 24, 2, 1, 60, 2, offset]));
        let st = atom(b"stts", &words(&[0, 1, 3, 25]));
        let table = atom(b"stbl", &[st, ct].concat());
        let edit = atom(b"edts", &atom(b"elst", &words(&[0, 1, 50, start, 65536])));
        let media = |kind: &[u8; 4]| {
            atom(
                b"mdia",
                &[
                    atom(b"hdlr", &[&[0u8; 8][..], kind].concat()),
                    atom(b"mdhd", &words(&[0, 0, 0, 600, 75])),
                    atom(b"minf", &table),
                ]
                .concat(),
            )
        };
        let audio = atom(b"trak", &[edit.clone(), media(b"soun")].concat());
        let video = atom(b"trak", &[edit, media(b"vide")].concat());
        let movie = atom(
            b"moov",
            &[atom(b"mvhd", &words(&[0, 0, 0, 600, 50])), audio, video].concat(),
        );
        [
            atom(b"ftyp", b"isom0000"),
            movie,
            atom(b"mdat", b"ctts elst untouched"),
        ]
        .concat()
    }

    #[test]
    fn export_video_original_and_session_guard() {
        let dir = tempfile::tempdir().unwrap();
        let session = crate::photo_export::Session::new();
        let bytes = fixture(1, -20, 60);
        let a = session.save_video(dir.path(), "Rocket-a", &bytes).unwrap();
        let b = session.save_video(dir.path(), "Rocket-a", &bytes).unwrap();
        assert_eq!(a.file_name().unwrap(), "Rocket-a.mp4");
        assert_eq!(b.file_name().unwrap(), "Rocket-a (1).mp4");
        assert_eq!(std::fs::read(a).unwrap(), bytes);
        assert_eq!(std::fs::read(b).unwrap(), bytes);
        assert!(session.save_video(dir.path(), "image", b"GIF89a").is_err());
        assert!(
            session
                .save_video(dir.path(), "short", &bytes[..bytes.len() - 1])
                .is_err()
        );
        session.cancel();
        assert!(session.save_video(dir.path(), "late", &bytes).is_err());
        assert_eq!(dir.path().read_dir().unwrap().count(), 2);
    }
    #[test]
    fn preserves_audio_and_video_presentation_times() {
        let mut data = fixture(1, -20, 60);
        let mut expected = data.clone();
        let at = |tag: &[u8]| data.windows(4).rposition(|v| v == tag).unwrap();
        // Ignore the deliberately misleading tag names in mdat.
        let end = at(b"mdat");
        let video = data[..end].windows(4).rposition(|v| v == b"ctts").unwrap();
        let edit = data[..end].windows(4).rposition(|v| v == b"elst").unwrap();

        expected[video + 16..video + 20].copy_from_slice(&0u32.to_be_bytes());
        expected[video + 24..video + 28].copy_from_slice(&(-80i32).to_be_bytes());
        expected[edit + 16..edit + 20].copy_from_slice(&0u32.to_be_bytes());
        assert!(normalize(&mut data).is_some());
        assert_eq!(data, expected);
        assert!(normalize(&mut data).is_none());
        assert_eq!(data, expected);
    }

    #[test]
    fn single_track_window_preserves_the_edit_duration() {
        let data = fixture(1, -20, 10);
        let movie = one(&data, 0..data.len(), b"moov").unwrap();
        let video = boxes(&data, movie, b"trak").unwrap().pop().unwrap();
        let track = atom(
            b"trak",
            &[
                atom(b"tkhd", &words(&[0, 0, 0, 0, 0, 50])),
                data[video].to_vec(),
            ]
            .concat(),
        );
        let mut file = [
            atom(
                b"moov",
                &[atom(b"mvhd", &words(&[0, 0, 0, 1200, 50])), track].concat(),
            ),
            atom(b"mdat", b"data"),
        ]
        .concat();
        let timing = normalize(&mut file).unwrap();
        assert_eq!(timing.window, Some((500000, 416666)));
        let ct = file.windows(4).position(|v| v == b"ctts").unwrap();
        assert_eq!(file[ct + 4], 0);
        assert_eq!(word(&file, ct + 16), Some(80));
        assert_eq!(word(&file, ct + 24), Some(0));
        let mvhd = one(&file, one(&file, 0..file.len(), b"moov").unwrap(), b"mvhd").unwrap();
        assert_eq!(word(&file[mvhd], 16), Some(110));
    }

    #[test]
    fn unsupported_or_truncated_input_is_untouched() {
        for mut b in [
            fixture(0, 10, 10),
            fixture(1, 0, 10),
            fixture(1, -20, -1),
            fixture(1, -20, 0),
            fixture(1, -20, 10),
            fixture(1, i32::MIN, 10),
            fixture(1, -20, i32::MAX),
        ] {
            let old = b.clone();
            assert!(normalize(&mut b).is_none());
            assert_eq!(b, old);
        }
        let data = fixture(1, -20, 60);
        for n in 0..data.len() {
            let mut part = data[..n].to_vec();
            assert!(normalize(&mut part).is_none());
            assert_eq!(part, data[..n]);
        }
    }
}
