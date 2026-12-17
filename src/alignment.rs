//! The edit operations that turn one string into another, of Levenshtein and Indel, and the opcodes that they make.
//!
//! rapidfuzz-cpp walks back through the matrix of the distances from its end and takes the first edit that fits, in
//! the order delete, insert, then replace or match; the common prefix and suffix are left out. This does the same on a
//! matrix of the differences between neighbouring cells, which its bit-parallel algorithms keep. It always has the full
//! matrix; rapidfuzz-cpp splits very large ones with Hirschberg's algorithm, where an alignment can differ but not its
//! length.
//!
//! Translated from rapidfuzz-cpp 3.3.4 (rapidfuzz/distance/Levenshtein_impl.hpp, LCSseq_impl.hpp and
//! details/types.hpp). Copyright © 2020-present Max Bachmann, under the MIT license in LICENSES/rapidfuzz-cpp.txt.

use serde::Serialize;

use dbdcx::Error;

/// The most cells of a matrix, two bits each: 16 MiB
const MAX_CELLS: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Operation {
    Equal,
    Replace,
    Insert,
    Delete,
}

/// An edit at positions of the two strings, in characters from 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Editop {
    pub operation: Operation,
    pub s1_pos: usize,
    pub s2_pos: usize,
}

/// A block of the same operation, `s1[s1_start..s1_end]` to `s2[s2_start..s2_end]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Opcode {
    pub operation: Operation,
    pub s1_start: usize,
    pub s1_end: usize,
    pub s2_start: usize,
    pub s2_end: usize,
}

/// A matrix of bits, a row for each character of s2 and a column for each of s1.
struct Bits {
    columns: usize,
    words: Vec<u64>,
}

impl Bits {
    fn new(rows: usize, columns: usize) -> Self {
        Self {
            columns,
            words: vec![0; (rows * columns).div_ceil(64)],
        }
    }

    fn set(&mut self, row: usize, column: usize) {
        let bit = row * self.columns + column;
        self.words[bit / 64] |= 1 << (bit % 64);
    }

    fn get(&self, row: usize, column: usize) -> bool {
        let bit = row * self.columns + column;
        self.words[bit / 64] & (1 << (bit % 64)) != 0
    }
}

/// The lengths of the common prefix and suffix.
fn common_affix(s1: &[char], s2: &[char]) -> (usize, usize) {
    let prefix = s1.iter().zip(s2).take_while(|(a, b)| a == b).count();
    let (s1, s2) = (&s1[prefix..], &s2[prefix..]);
    let suffix = s1.iter().rev().zip(s2.iter().rev()).take_while(|(a, b)| a == b).count();
    (prefix, suffix)
}

fn check_size(s1: &[char], s2: &[char]) -> Result<(), Error> {
    match s1.len().checked_mul(s2.len()) {
        Some(cells) if cells <= MAX_CELLS => Ok(()),
        _ => Err(Error::new(format!(
            "the strings are too long for edit operations: {} and {} characters differ",
            s1.len(),
            s2.len()
        ))),
    }
}

/// The edits of the Levenshtein distance with uniform weights.
pub fn levenshtein_editops(s1: &[char], s2: &[char]) -> Result<Vec<Editop>, Error> {
    let (prefix, suffix) = common_affix(s1, s2);
    let (s1, s2) = (&s1[prefix..s1.len() - suffix], &s2[prefix..s2.len() - suffix]);
    check_size(s1, s2)?;
    let (len1, len2) = (s1.len(), s2.len());
    // vp, vn: whether D[col + 1][row + 1] is D[col][row + 1] plus or minus 1, D[i][j] the distance of s1[..i], s2[..j]
    let mut vp = Bits::new(len2, len1);
    let mut vn = Bits::new(len2, len1);
    let mut previous: Vec<usize> = (0..=len1).collect();
    let mut current = vec![0; len1 + 1];
    for (row, &c2) in s2.iter().enumerate() {
        current[0] = row + 1;
        for col in 0..len1 {
            let replace = previous[col] + usize::from(s1[col] != c2);
            current[col + 1] = replace.min(previous[col + 1] + 1).min(current[col] + 1);
            if current[col + 1] > current[col] {
                vp.set(row, col);
            } else if current[col + 1] < current[col] {
                vn.set(row, col);
            }
        }
        std::mem::swap(&mut previous, &mut current);
    }
    let distance = previous[len1];
    let mut editops = vec![None; distance];
    let mut dist = distance;
    let (mut col, mut row) = (len1, len2);
    let mut push = |dist: &mut usize, operation, col: usize, row: usize| {
        *dist -= 1;
        editops[*dist] = Some(Editop {
            operation,
            s1_pos: col + prefix,
            s2_pos: row + prefix,
        });
    };
    while row != 0 && col != 0 {
        if vp.get(row - 1, col - 1) {
            col -= 1;
            push(&mut dist, Operation::Delete, col, row);
        } else {
            row -= 1;
            if row != 0 && vn.get(row - 1, col - 1) {
                push(&mut dist, Operation::Insert, col, row);
            } else {
                col -= 1;
                if s1[col] != s2[row] {
                    push(&mut dist, Operation::Replace, col, row);
                }
            }
        }
    }
    while col != 0 {
        col -= 1;
        push(&mut dist, Operation::Delete, col, row);
    }
    while row != 0 {
        row -= 1;
        push(&mut dist, Operation::Insert, col, row);
    }
    Ok(editops.into_iter().flatten().collect())
}

/// The edits of the Indel distance: the characters that are not in the longest common subsequence.
pub fn indel_editops(s1: &[char], s2: &[char]) -> Result<Vec<Editop>, Error> {
    let (prefix, suffix) = common_affix(s1, s2);
    let (s1, s2) = (&s1[prefix..s1.len() - suffix], &s2[prefix..s2.len() - suffix]);
    check_size(s1, s2)?;
    let (len1, len2) = (s1.len(), s2.len());
    // same: whether L[col + 1][row + 1] is L[col][row + 1], L[i][j] the longest common subsequence of s1[..i], s2[..j]
    let mut same = Bits::new(len2, len1);
    let mut previous = vec![0; len1 + 1];
    let mut current = vec![0; len1 + 1];
    for (row, &c2) in s2.iter().enumerate() {
        for col in 0..len1 {
            current[col + 1] = if s1[col] == c2 {
                previous[col] + 1
            } else {
                previous[col + 1].max(current[col])
            };
            if current[col + 1] == current[col] {
                same.set(row, col);
            }
        }
        std::mem::swap(&mut previous, &mut current);
    }
    let distance = len1 + len2 - 2 * previous[len1];
    let mut editops = vec![None; distance];
    let mut dist = distance;
    let (mut col, mut row) = (len1, len2);
    let mut push = |dist: &mut usize, operation, col: usize, row: usize| {
        *dist -= 1;
        editops[*dist] = Some(Editop {
            operation,
            s1_pos: col + prefix,
            s2_pos: row + prefix,
        });
    };
    if distance != 0 {
        while row != 0 && col != 0 {
            if same.get(row - 1, col - 1) {
                col -= 1;
                push(&mut dist, Operation::Delete, col, row);
            } else {
                row -= 1;
                if row != 0 && !same.get(row - 1, col - 1) {
                    push(&mut dist, Operation::Insert, col, row);
                } else {
                    col -= 1;
                }
            }
        }
        while col != 0 {
            col -= 1;
            push(&mut dist, Operation::Delete, col, row);
        }
        while row != 0 {
            row -= 1;
            push(&mut dist, Operation::Insert, col, row);
        }
    }
    Ok(editops.into_iter().flatten().collect())
}

/// The opcodes of edit operations: blocks of the same operation, and blocks of equal characters between them.
pub fn opcodes(editops: &[Editop], src_len: usize, dest_len: usize) -> Vec<Opcode> {
    let mut opcodes = vec![];
    let (mut src_pos, mut dest_pos) = (0, 0);
    let mut i = 0;
    while i < editops.len() {
        if src_pos < editops[i].s1_pos || dest_pos < editops[i].s2_pos {
            opcodes.push(Opcode {
                operation: Operation::Equal,
                s1_start: src_pos,
                s1_end: editops[i].s1_pos,
                s2_start: dest_pos,
                s2_end: editops[i].s2_pos,
            });
            src_pos = editops[i].s1_pos;
            dest_pos = editops[i].s2_pos;
        }
        let (src_begin, dest_begin) = (src_pos, dest_pos);
        let operation = editops[i].operation;
        loop {
            match operation {
                Operation::Equal => {}
                Operation::Replace => {
                    src_pos += 1;
                    dest_pos += 1;
                }
                Operation::Insert => dest_pos += 1,
                Operation::Delete => src_pos += 1,
            }
            i += 1;
            let next = editops.get(i);
            if !next.is_some_and(|op| op.operation == operation && op.s1_pos == src_pos && op.s2_pos == dest_pos) {
                break;
            }
        }
        opcodes.push(Opcode {
            operation,
            s1_start: src_begin,
            s1_end: src_pos,
            s2_start: dest_begin,
            s2_end: dest_pos,
        });
    }
    if src_pos < src_len || dest_pos < dest_len {
        opcodes.push(Opcode {
            operation: Operation::Equal,
            s1_start: src_pos,
            s1_end: src_len,
            s2_start: dest_pos,
            s2_end: dest_len,
        });
    }
    opcodes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(text: &str) -> Vec<char> {
        text.chars().collect()
    }

    fn editop(operation: Operation, s1_pos: usize, s2_pos: usize) -> Editop {
        Editop {
            operation,
            s1_pos,
            s2_pos,
        }
    }

    #[test]
    fn finds_the_edits_of_rapidfuzz() {
        use Operation::{Delete, Insert, Replace};
        let (kitten, sitting) = (chars("kitten"), chars("sitting"));
        let expected = [editop(Replace, 0, 0), editop(Replace, 4, 4), editop(Insert, 6, 6)];
        assert_eq!(levenshtein_editops(&kitten, &sitting).unwrap(), expected);
        let expected = [
            editop(Insert, 0, 0),
            editop(Delete, 0, 1),
            editop(Insert, 4, 4),
            editop(Delete, 4, 5),
            editop(Insert, 6, 6),
        ];
        assert_eq!(indel_editops(&kitten, &sitting).unwrap(), expected);
        assert_eq!(
            levenshtein_editops(&chars("café"), &chars("cafe")).unwrap(),
            [editop(Replace, 3, 3)]
        );
    }

    #[test]
    fn makes_opcodes() {
        let (kitten, sitting) = (chars("kitten"), chars("sitting"));
        let editops = levenshtein_editops(&kitten, &sitting).unwrap();
        let blocks: Vec<_> = opcodes(&editops, kitten.len(), sitting.len())
            .iter()
            .map(|op| (op.operation, op.s1_start, op.s1_end, op.s2_start, op.s2_end))
            .collect();
        use Operation::{Equal, Insert, Replace};
        let expected = [
            (Replace, 0, 1, 0, 1),
            (Equal, 1, 4, 1, 4),
            (Replace, 4, 5, 4, 5),
            (Equal, 5, 6, 5, 6),
            (Insert, 6, 6, 6, 7),
        ];
        assert_eq!(blocks, expected);
        assert!(opcodes(&[], 0, 0).is_empty());
        assert_eq!(opcodes(&[], 3, 3).len(), 1);
    }

    #[test]
    fn refuses_huge_matrices() {
        let long = vec!['a'; 20_000];
        let other = vec!['b'; 20_000];
        assert!(levenshtein_editops(&long, &other).is_err());
    }
}
