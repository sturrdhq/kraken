//! Where a large program is cut into C files.
//!
//! Clang compiles a file again if anything in it changes. So a change must not move the cuts, or a new function would
//! change all files behind it. Whether there is a cut between two functions only depends on the functions near it: every
//! gap gets a score from the names, and one with the highest score far and wide is a cut. In a build with `--release`, a
//! file that is still long is cut again at its best gap, so that a change seldom builds a long file. In `--debug`, clang
//! is quick enough for a long file, and more files would make the first build longer.

use std::ops::Range;

/// How many functions on both sides a gap is compared with. A file has half of it at least, and twice of it at most where
/// the starts of source files leave a gap for a cut.
///
/// More files make the next build shorter, but each one reads the header again. So a very large program has larger files.
fn reach(functions: usize) -> usize {
    match functions {
        0..700 => 16,
        700..1400 => 32,
        _ => 48,
    }
}

/// The functions of a program, each with its source file, as one range for each C file. With `again`, long files are cut
/// once more.
pub fn files(functions: &[(&str, usize)], again: bool) -> Vec<Range<usize>> {
    let reach = reach(functions.len());
    let scores: Vec<(bool, u64)> = (0..functions.len()).map(|at| score(functions, at)).collect();
    // Of two with the same score, the first one is the cut.
    let is_cut = |at: &usize| {
        let before = &scores[at.saturating_sub(reach)..*at];
        let after = &scores[*at..(at + reach + 1).min(scores.len())];
        before.iter().all(|score| *score < scores[*at]) && after.iter().all(|score| *score <= scores[*at])
    };
    // No file with only a few functions at the start and the end. The gaps there still count for the ones next to them, so
    // the functions at the start of a source file stay together even if there is no cut in front of them.
    let few = reach / 2;
    let mut starts = vec![0];
    starts.extend((few..functions.len().saturating_sub(few)).filter(is_cut));
    let ends = starts[1..].iter().copied().chain([functions.len()]);
    let mut files = Vec::new();
    for (start, end) in starts.iter().copied().zip(ends) {
        match again {
            true => cut_again(&scores, start..end, reach, &mut files),
            false => files.push(start..end),
        }
    }
    files
}

/// Cuts a file with more than twice the reach at its best gap that leaves half the reach on both sides, and those parts
/// again if they are still too long. It only looks at the names in the file, so a new function still changes one file in
/// most cases. As in the first cut, no cut is within the reach behind the start of a source file.
fn cut_again(scores: &[(bool, u64)], file: Range<usize>, reach: usize, files: &mut Vec<Range<usize>>) {
    let least = reach / 2;
    let can_cut = |at: &usize| {
        let before = &scores[at.saturating_sub(reach).max(file.start)..*at];
        scores[*at].0 || !before.iter().any(|score| score.0)
    };
    // Of two with the same score, the first one is the cut.
    let best = (file.start + least..=file.end.saturating_sub(least)).rev().filter(can_cut).max_by_key(|at| scores[*at]);
    match best {
        Some(at) if file.len() > reach * 2 => {
            cut_again(scores, file.start..at, reach, files);
            cut_again(scores, at..file.end, reach, files);
        }
        _ => files.push(file),
    }
}

/// The score of the gap in front of a function. The start of a source file comes first, because its functions call each
/// other: right after it, a cut would take the first function away from the ones it needs. The rest is a number that has
/// nothing to do with the program, but is always the same.
fn score(functions: &[(&str, usize)], at: usize) -> (bool, u64) {
    let (name, source) = functions[at];
    (at > 0 && functions[at - 1].1 != source, hash(name))
}

/// FNV-1a, with the low bits mixed into the high ones at the end. Without that, `f120` and `f121` would be nearly the
/// same number, and the cuts wouldn't be spread evenly.
fn hash(text: &str) -> u64 {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash: u64, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
    });
    (hash ^ (hash >> 32)).wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Source files of 7 to 90 functions.
    fn program(count: usize) -> Vec<(String, usize)> {
        let mut functions = Vec::new();
        let mut source = 0;
        while functions.len() < count {
            source += 1;
            let size = 7 + hash(&format!("size {source}")) as usize % 84;
            functions.extend((0..size).map(|i| (format!("work{source}_{i}"), source)));
        }
        functions.truncate(count);
        functions
    }

    fn cut(program: &[(String, usize)], again: bool) -> Vec<Vec<(String, usize)>> {
        let functions: Vec<(&str, usize)> = program.iter().map(|(name, source)| (&name[..], *source)).collect();
        files(&functions, again).into_iter().map(|range| program[range].to_vec()).collect()
    }

    #[test]
    fn every_function_is_in_one_file_and_none_is_very_large() {
        let counts = [0, 1, 7, 8, 16, 17, 60, 99, 400, 699, 700, 1399, 1400, 3000, 9000];
        for (count, again) in counts.into_iter().flat_map(|count| [(count, false), (count, true)]) {
            let program = program(count);
            let files = cut(&program, again);
            assert_eq!(files.concat(), program);
            let reach = reach(count);
            let (longest, most) = match again {
                // Not fewer than the reach in a file on average.
                true => (reach * 2, 3 + count / reach),
                // About one file for 33, 65 and 97 functions.
                false => (reach * 6, 3 + count / (reach * 3 / 2)),
            };
            let at = format!("{count} {again}");
            assert!(files.iter().all(|file| file.len() <= longest), "{at}: {:?}", files.iter().map(Vec::len).max());
            assert!(count < 60 || files.len() >= 2, "{at}");
            assert!(count < 60 || files.iter().all(|file| file.len() >= reach / 2), "{at}");
            assert!(files.len() <= most, "{at}: {}", files.len());
        }
    }

    #[test]
    fn a_new_function_changes_two_files_at_most_nearly_always() {
        let program = program(600);
        for again in [false, true] {
            let before = cut(&program, again);
            let mut changed = Vec::new();
            for at in 0..=program.len() {
                let mut more = program.clone();
                let source = program[at.min(program.len() - 1)].1;
                more.insert(at, (format!("brand_new_{at}"), source));
                changed.push(cut(&more, again).iter().filter(|file| !before.contains(file)).count());
            }
            let all: usize = changed.iter().sum();
            // 4 only once in 601: the new function is a cut, and the file in front of it gets so long that it is cut again.
            let most = if again { 4 } else { 3 };
            assert!(changed.iter().all(|count| (1..=most).contains(count)), "{again} {changed:?}");
            assert!(changed.iter().filter(|count| **count > 2).count() <= 3, "{again} {changed:?}");
            assert!(all < program.len() * 3 / 2, "{again} {all}");
        }
    }

    #[test]
    fn no_cut_is_right_after_the_start_of_a_source_file() {
        for (first, again) in (1..104).flat_map(|first| [(first, false), (first, true)]) {
            let functions: Vec<(String, usize)> =
                (0..120).map(|i| (format!("work{i}"), usize::from(i >= first))).collect();
            let files = cut(&functions, again);
            let together = &functions[first..first + 16];
            assert!(files.iter().any(|file| file.windows(16).any(|some| some == together)), "{first} {again}");
            // Only close to the start and the end of the program, there is no cut in front of them.
            let is_first = files.iter().any(|file| file[0] == together[0]);
            assert_eq!(is_first, first >= 8, "{first} {again}");
        }
    }
}
