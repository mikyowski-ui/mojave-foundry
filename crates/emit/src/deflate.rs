//! A deterministic zlib (RFC 1950) encoder over DEFLATE (RFC 1951).
//!
//! The pinned `vault-formats` decodes zlib (`vault_formats::inflate`) and
//! writes only stored blocks, which do not compress. This encoder is the
//! local stand-in: hash-chain LZ77 with one step of lazy matching, then for
//! each block of at most [`BLOCK_TOKENS`] tokens whichever of a dynamic
//! Huffman block, a fixed Huffman block or stored blocks is smallest.
//!
//! **Determinism.** The output is a function of the input bytes alone: no
//! hashing of addresses, no threads, no timing, and every tie (equal match
//! lengths, equal Huffman weights, equal block costs) is broken by a fixed
//! rule (nearer match, lower symbol, the order dynamic, fixed, stored).
//!
//! Everything it writes is read back by `vault_formats::inflate` in the
//! tests, and `emit::backdrop` re-reads every chunk it writes through the
//! engine's own `BackdropChunk::parse`.

use vault_formats::inflate::adler32;

/// Tokens per block; each block gets its own Huffman codes.
pub const BLOCK_TOKENS: usize = 1 << 16;
const WINDOW: usize = 32 * 1024;
const MIN_MATCH: usize = 3;
const MAX_MATCH: usize = 258;
const HASH_BITS: u32 = 15;
/// Candidates examined per position.
const MAX_CHAIN: usize = 96;
/// A match this long is taken without looking further.
const NICE_MATCH: usize = 128;
const NONE: u32 = u32::MAX;
const END_OF_BLOCK: usize = 256;
const LITERAL_SYMBOLS: usize = 286;
const DISTANCE_SYMBOLS: usize = 30;

const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DISTANCE_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DISTANCE_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
const CODE_LENGTH_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// A zlib stream of `data`: header `78 9C`, DEFLATE blocks, Adler-32.
pub fn zlib_compress(data: &[u8]) -> Vec<u8> {
    let mut out = BitWriter::default();
    out.bytes.extend_from_slice(&[0x78, 0x9C]);
    deflate(data, &mut out);
    out.align();
    let mut bytes = out.bytes;
    bytes.extend_from_slice(&adler32(data).to_be_bytes());
    bytes
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token {
    Literal(u8),
    Match { length: u16, distance: u16 },
}

#[derive(Default)]
struct BitWriter {
    bytes: Vec<u8>,
    acc: u64,
    count: u32,
}

impl BitWriter {
    /// The low `bits` bits of `value`, least significant first.
    fn put(&mut self, value: u32, bits: u32) {
        debug_assert!(bits <= 32);
        self.acc |= u64::from(value) << self.count;
        self.count += bits;
        while self.count >= 8 {
            self.bytes.push(self.acc as u8);
            self.acc >>= 8;
            self.count -= 8;
        }
    }

    fn align(&mut self) {
        if self.count > 0 {
            self.bytes.push(self.acc as u8);
            self.acc = 0;
            self.count = 0;
        }
    }
}

/// LZ77 over the whole input with hash chains.
struct Matcher<'a> {
    data: &'a [u8],
    head: Vec<u32>,
    prev: Vec<u32>,
}

impl<'a> Matcher<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            head: vec![NONE; 1 << HASH_BITS],
            prev: vec![NONE; data.len()],
        }
    }

    fn hash(&self, at: usize) -> usize {
        let d = self.data;
        let value = (u32::from(d[at]) << 16) | (u32::from(d[at + 1]) << 8) | u32::from(d[at + 2]);
        (value.wrapping_mul(0x9E37_79B1) >> (32 - HASH_BITS)) as usize
    }

    fn insert(&mut self, at: usize) {
        if at + MIN_MATCH <= self.data.len() {
            let hash = self.hash(at);
            self.prev[at] = self.head[hash];
            self.head[hash] = at as u32;
        }
    }

    /// The longest earlier match at `at` (length, distance); length 0 when
    /// none reaches [`MIN_MATCH`]. Ties keep the nearest.
    fn longest(&self, at: usize) -> (usize, usize) {
        let data = self.data;
        if at + MIN_MATCH > data.len() {
            return (0, 0);
        }
        let limit = MAX_MATCH.min(data.len() - at);
        let (mut best, mut best_distance) = (0usize, 0usize);
        let mut candidate = self.head[self.hash(at)];
        let mut steps = 0;
        while candidate != NONE && steps < MAX_CHAIN {
            let from = candidate as usize;
            let distance = at - from;
            if distance > WINDOW {
                break;
            }
            if data[from + best.min(limit - 1)] == data[at + best.min(limit - 1)] {
                let mut length = 0;
                while length < limit && data[from + length] == data[at + length] {
                    length += 1;
                }
                if length > best {
                    best = length;
                    best_distance = distance;
                    if length >= limit || length >= NICE_MATCH {
                        break;
                    }
                }
            }
            candidate = self.prev[from];
            steps += 1;
        }
        if best >= MIN_MATCH {
            (best, best_distance)
        } else {
            (0, 0)
        }
    }
}

fn tokens(data: &[u8]) -> Vec<Token> {
    let mut matcher = Matcher::new(data);
    let mut out = Vec::new();
    let mut at = 0;
    let mut pending: Option<(usize, usize)> = None;
    while at < data.len() {
        let (length, distance) = pending.take().unwrap_or_else(|| matcher.longest(at));
        matcher.insert(at);
        if length < MIN_MATCH {
            out.push(Token::Literal(data[at]));
            at += 1;
            continue;
        }
        if length < NICE_MATCH && at + 1 < data.len() {
            let next = matcher.longest(at + 1);
            if next.0 > length {
                out.push(Token::Literal(data[at]));
                at += 1;
                pending = Some(next);
                continue;
            }
        }
        out.push(Token::Match {
            length: length as u16,
            distance: distance as u16,
        });
        for k in at + 1..at + length {
            matcher.insert(k);
        }
        at += length;
    }
    out
}

fn length_symbol(length: u16) -> usize {
    LENGTH_BASE.partition_point(|base| *base <= length) - 1
}

fn distance_symbol(distance: u16) -> usize {
    DISTANCE_BASE.partition_point(|base| *base <= distance) - 1
}

/// Huffman code lengths for `freqs`, none above `limit`: an unused symbol
/// gets 0, a lone used symbol 1. Over the limit, the weights are halved
/// (a used symbol keeping at least 1) until the code fits; with every
/// weight equal it is a balanced tree, so this ends.
fn code_lengths(freqs: &[u32], limit: u8) -> Vec<u8> {
    let mut weights = freqs.to_vec();
    loop {
        let lengths = huffman(&weights);
        if lengths.iter().all(|&length| length <= limit) {
            return lengths;
        }
        for weight in &mut weights {
            if *weight > 0 {
                *weight = (*weight >> 1).max(1);
            }
        }
    }
}

/// Unlimited Huffman depths; leaves ordered by (weight, symbol), merges by
/// the two-queue method preferring a leaf on equal weight.
fn huffman(weights: &[u32]) -> Vec<u8> {
    let mut lengths = vec![0u8; weights.len()];
    let mut leaves: Vec<(u64, usize)> = weights
        .iter()
        .enumerate()
        .filter(|(_, weight)| **weight > 0)
        .map(|(symbol, weight)| (u64::from(*weight), symbol))
        .collect();
    match leaves.len() {
        0 => return lengths,
        1 => {
            lengths[leaves[0].1] = 1;
            return lengths;
        }
        _ => {}
    }
    leaves.sort_unstable();
    let m = leaves.len();
    // Nodes 0..m are the leaves in order, m.. the merged nodes.
    let mut weight: Vec<u64> = leaves.iter().map(|leaf| leaf.0).collect();
    let mut parent = vec![usize::MAX; 2 * m - 1];
    let (mut next_leaf, mut next_node) = (0usize, m);
    /// The lighter of the next leaf and the next merged node (a leaf on a
    /// tie), taken from its queue.
    fn pick(weight: &[u64], leaves: usize, next_leaf: &mut usize, next_node: &mut usize) -> usize {
        let leaf = (*next_leaf < leaves).then(|| weight[*next_leaf]);
        let node = (*next_node < weight.len()).then(|| weight[*next_node]);
        let queue = match (leaf, node) {
            (Some(l), Some(n)) if n < l => next_node,
            (Some(_), _) => next_leaf,
            _ => next_node,
        };
        *queue += 1;
        *queue - 1
    }
    for _ in 0..m - 1 {
        let a = pick(&weight, m, &mut next_leaf, &mut next_node);
        let b = pick(&weight, m, &mut next_leaf, &mut next_node);
        let id = weight.len();
        weight.push(weight[a] + weight[b]);
        parent[a] = id;
        parent[b] = id;
    }
    let mut depth = vec![0u32; 2 * m - 1];
    for node in (0..2 * m - 2).rev() {
        depth[node] = depth[parent[node]] + 1;
    }
    for (index, (_, symbol)) in leaves.iter().enumerate() {
        lengths[*symbol] = depth[index].min(255) as u8;
    }
    lengths
}

/// Canonical codes (RFC 1951 3.2.2), bit-reversed for LSB-first output.
fn codes(lengths: &[u8]) -> Vec<u16> {
    let mut count = [0u16; 16];
    for &length in lengths {
        count[usize::from(length)] += 1;
    }
    count[0] = 0;
    let mut next = [0u16; 16];
    let mut code = 0u16;
    for bits in 1..16 {
        code = (code + count[bits - 1]) << 1;
        next[bits] = code;
    }
    lengths
        .iter()
        .map(|&length| {
            if length == 0 {
                return 0;
            }
            let value = next[usize::from(length)];
            next[usize::from(length)] += 1;
            value.reverse_bits() >> (16 - u32::from(length))
        })
        .collect()
}

fn fixed_lengths() -> (Vec<u8>, Vec<u8>) {
    let mut literal = vec![0u8; 288];
    literal[..144].fill(8);
    literal[144..256].fill(9);
    literal[256..280].fill(7);
    literal[280..].fill(8);
    (literal, vec![5u8; DISTANCE_SYMBOLS])
}

/// The code-length symbols (RFC 1951 3.2.7) of `lengths`: (symbol, extra).
fn run_lengths(lengths: &[u8]) -> Vec<(u8, u8)> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < lengths.len() {
        let value = lengths[at];
        let mut run = 1;
        while at + run < lengths.len() && lengths[at + run] == value {
            run += 1;
        }
        at += run;
        if value == 0 {
            while run >= 11 {
                let take = run.min(138);
                out.push((18, (take - 11) as u8));
                run -= take;
            }
            if run >= 3 {
                out.push((17, (run - 3) as u8));
                run = 0;
            }
            out.extend(std::iter::repeat_n((0, 0), run));
        } else {
            out.push((value, 0));
            run -= 1;
            while run >= 3 {
                let take = run.min(6);
                out.push((16, (take - 3) as u8));
                run -= take;
            }
            out.extend(std::iter::repeat_n((value, 0), run));
        }
    }
    out
}

fn extra_bits(symbol: u8) -> u32 {
    match symbol {
        16 => 2,
        17 => 3,
        18 => 7,
        _ => 0,
    }
}

/// The block's symbols' bit cost under the given lengths.
fn data_bits(tokens: &[Token], literal: &[u8], distance: &[u8]) -> u64 {
    let mut bits = u64::from(literal[END_OF_BLOCK]);
    for token in tokens {
        bits += match *token {
            Token::Literal(byte) => u64::from(literal[usize::from(byte)]),
            Token::Match {
                length,
                distance: d,
            } => {
                let l = length_symbol(length);
                let s = distance_symbol(d);
                u64::from(literal[257 + l])
                    + u64::from(LENGTH_EXTRA[l])
                    + u64::from(distance[s])
                    + u64::from(DISTANCE_EXTRA[s])
            }
        };
    }
    bits
}

struct Dynamic {
    literal: Vec<u8>,
    distance: Vec<u8>,
    literal_count: usize,
    distance_count: usize,
    runs: Vec<(u8, u8)>,
    code_code: Vec<u8>,
    code_count: usize,
}

impl Dynamic {
    fn new(tokens: &[Token]) -> Self {
        let mut literal_freq = vec![0u32; LITERAL_SYMBOLS];
        let mut distance_freq = vec![0u32; DISTANCE_SYMBOLS];
        literal_freq[END_OF_BLOCK] = 1;
        for token in tokens {
            match *token {
                Token::Literal(byte) => literal_freq[usize::from(byte)] += 1,
                Token::Match { length, distance } => {
                    literal_freq[257 + length_symbol(length)] += 1;
                    distance_freq[distance_symbol(distance)] += 1;
                }
            }
        }
        let literal = code_lengths(&literal_freq, 15);
        let mut distance = code_lengths(&distance_freq, 15);
        if distance.iter().all(|&length| length == 0) {
            // One distance code is still described (RFC 1951 3.2.7).
            distance[0] = 1;
        }
        let literal_count = 257.max(literal.iter().rposition(|&l| l != 0).unwrap_or(0) + 1);
        let distance_count = 1.max(distance.iter().rposition(|&l| l != 0).unwrap_or(0) + 1);
        let mut all = literal[..literal_count].to_vec();
        all.extend_from_slice(&distance[..distance_count]);
        let runs = run_lengths(&all);
        let mut code_freq = [0u32; 19];
        for (symbol, _) in &runs {
            code_freq[usize::from(*symbol)] += 1;
        }
        let code_code = code_lengths(&code_freq, 7);
        let code_count = 4.max(
            CODE_LENGTH_ORDER
                .iter()
                .rposition(|&symbol| code_code[symbol] != 0)
                .unwrap_or(0)
                + 1,
        );
        Self {
            literal,
            distance,
            literal_count,
            distance_count,
            runs,
            code_code,
            code_count,
        }
    }

    fn header_bits(&self) -> u64 {
        let mut bits = 5 + 5 + 4 + 3 * self.code_count as u64;
        for (symbol, _) in &self.runs {
            bits +=
                u64::from(self.code_code[usize::from(*symbol)]) + u64::from(extra_bits(*symbol));
        }
        bits
    }

    fn write_header(&self, out: &mut BitWriter) {
        out.put((self.literal_count - 257) as u32, 5);
        out.put((self.distance_count - 1) as u32, 5);
        out.put((self.code_count - 4) as u32, 4);
        for &symbol in &CODE_LENGTH_ORDER[..self.code_count] {
            out.put(u32::from(self.code_code[symbol]), 3);
        }
        let codes = codes(&self.code_code);
        for &(symbol, extra) in &self.runs {
            let s = usize::from(symbol);
            out.put(u32::from(codes[s]), u32::from(self.code_code[s]));
            let bits = extra_bits(symbol);
            if bits > 0 {
                out.put(u32::from(extra), bits);
            }
        }
    }
}

fn write_symbols(out: &mut BitWriter, tokens: &[Token], literal: &[u8], distance: &[u8]) {
    let literal_codes = codes(literal);
    let distance_codes = codes(distance);
    for token in tokens {
        match *token {
            Token::Literal(byte) => {
                let s = usize::from(byte);
                out.put(u32::from(literal_codes[s]), u32::from(literal[s]));
            }
            Token::Match {
                length,
                distance: d,
            } => {
                let l = length_symbol(length);
                out.put(
                    u32::from(literal_codes[257 + l]),
                    u32::from(literal[257 + l]),
                );
                if LENGTH_EXTRA[l] > 0 {
                    out.put(
                        u32::from(length - LENGTH_BASE[l]),
                        u32::from(LENGTH_EXTRA[l]),
                    );
                }
                let s = distance_symbol(d);
                out.put(u32::from(distance_codes[s]), u32::from(distance[s]));
                if DISTANCE_EXTRA[s] > 0 {
                    out.put(
                        u32::from(d - DISTANCE_BASE[s]),
                        u32::from(DISTANCE_EXTRA[s]),
                    );
                }
            }
        }
    }
    out.put(
        u32::from(literal_codes[END_OF_BLOCK]),
        u32::from(literal[END_OF_BLOCK]),
    );
}

fn write_stored(out: &mut BitWriter, raw: &[u8], last: bool) {
    let mut pieces = raw.chunks(0xFFFF).peekable();
    if pieces.peek().is_none() {
        out.put(u32::from(last), 1);
        out.put(0, 2);
        out.align();
        out.bytes.extend_from_slice(&[0, 0, 0xFF, 0xFF]);
        return;
    }
    while let Some(piece) = pieces.next() {
        let final_piece = pieces.peek().is_none();
        out.put(u32::from(last && final_piece), 1);
        out.put(0, 2);
        out.align();
        let length = piece.len() as u16;
        out.bytes.extend_from_slice(&length.to_le_bytes());
        out.bytes.extend_from_slice(&(!length).to_le_bytes());
        out.bytes.extend_from_slice(piece);
    }
}

fn token_bytes(token: &Token) -> usize {
    match token {
        Token::Literal(_) => 1,
        Token::Match { length, .. } => usize::from(*length),
    }
}

fn deflate(data: &[u8], out: &mut BitWriter) {
    let tokens = tokens(data);
    let blocks: Vec<&[Token]> = if tokens.is_empty() {
        vec![&[]]
    } else {
        tokens.chunks(BLOCK_TOKENS).collect()
    };
    let (fixed_literal, fixed_distance) = fixed_lengths();
    let mut start = 0;
    let count = blocks.len();
    for (index, block) in blocks.into_iter().enumerate() {
        let last = index + 1 == count;
        let length: usize = block.iter().map(token_bytes).sum();
        let raw = &data[start..start + length];
        start += length;
        let dynamic = Dynamic::new(block);
        let dynamic_bits =
            3 + dynamic.header_bits() + data_bits(block, &dynamic.literal, &dynamic.distance);
        let fixed_bits = 3 + data_bits(block, &fixed_literal, &fixed_distance);
        let pieces = raw.len().div_ceil(0xFFFF).max(1) as u64;
        let stored_bits = pieces * (3 + 7 + 32) + 8 * raw.len() as u64;
        if dynamic_bits <= fixed_bits && dynamic_bits <= stored_bits {
            out.put(u32::from(last), 1);
            out.put(2, 2);
            dynamic.write_header(out);
            write_symbols(out, block, &dynamic.literal, &dynamic.distance);
        } else if fixed_bits <= stored_bits {
            out.put(u32::from(last), 1);
            out.put(1, 2);
            write_symbols(out, block, &fixed_literal, &fixed_distance);
        } else {
            write_stored(out, raw, last);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vault_formats::inflate::zlib_decompress;

    fn round_trip(data: &[u8]) -> usize {
        let packed = zlib_compress(data);
        assert_eq!(zlib_decompress(&packed, data.len()).unwrap(), data);
        assert_eq!(zlib_compress(data), packed, "deterministic");
        packed.len()
    }

    /// A fixed pseudo-random stream (xorshift), for incompressible input.
    fn noise(len: usize, mut state: u32) -> Vec<u8> {
        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u8
            })
            .collect()
    }

    #[test]
    fn empty_and_tiny_inputs_round_trip() {
        round_trip(&[]);
        round_trip(&[7]);
        round_trip(&[7, 7]);
        round_trip(&[1, 2, 3]);
        round_trip(b"aaaa");
    }

    #[test]
    fn runs_compress_and_round_trip() {
        let zeros = vec![0u8; 512 * 512];
        assert!(round_trip(&zeros) < 1200);
        let mut stripes = Vec::new();
        for row in 0..300u32 {
            for x in 0..700u32 {
                stripes.push(((x / 7 + row / 3) % 11) as u8 + 33);
            }
        }
        let size = round_trip(&stripes);
        assert!(size * 10 < stripes.len(), "{size}");
    }

    #[test]
    fn noise_falls_back_to_stored_blocks() {
        let data = noise(200_000, 0x1234_5678);
        let size = round_trip(&data);
        // Never much worse than storing it.
        assert!(size <= data.len() + data.len() / 1000 + 64, "{size}");
    }

    #[test]
    fn skewed_literals_use_dynamic_codes() {
        // Few distinct bytes, no repeats long enough to match well.
        let data: Vec<u8> = noise(100_000, 99).iter().map(|b| b % 5).collect();
        let size = round_trip(&data);
        assert!(size < data.len() / 2, "{size}");
    }

    #[test]
    fn long_inputs_span_several_blocks() {
        let mut data = noise(150_000, 7);
        data.extend(std::iter::repeat_n(9u8, 70_000));
        data.extend(noise(80_000, 8).iter().map(|b| b & 3));
        round_trip(&data);
    }

    #[test]
    fn huffman_lengths_respect_the_limit_and_are_complete() {
        // Fibonacci weights force a deep tree.
        let mut freqs = vec![0u32; 40];
        let (mut a, mut b) = (1u32, 1u32);
        for f in freqs.iter_mut().take(30) {
            *f = a;
            let next = a.saturating_add(b);
            a = b;
            b = next;
        }
        for limit in [7u8, 15] {
            let lengths = code_lengths(&freqs, limit);
            assert!(lengths.iter().all(|&l| l <= limit));
            let kraft: f64 = lengths
                .iter()
                .filter(|&&l| l > 0)
                .map(|&l| 0.5f64.powi(i32::from(l)))
                .sum();
            assert!((kraft - 1.0).abs() < 1e-12, "{kraft}");
        }
    }

    #[test]
    fn symbol_tables_match_the_rfc() {
        assert_eq!(length_symbol(3), 0);
        assert_eq!(length_symbol(10), 7);
        assert_eq!(length_symbol(11), 8);
        assert_eq!(length_symbol(257), 27);
        assert_eq!(length_symbol(258), 28);
        assert_eq!(distance_symbol(1), 0);
        assert_eq!(distance_symbol(4), 3);
        assert_eq!(distance_symbol(5), 4);
        assert_eq!(distance_symbol(32768), 29);
    }
}
