// SplitMix64. The same seed gives the same input on every platform and build.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, limit: usize) -> usize {
        assert!(limit > 0);
        (self.next() % limit as u64) as usize
    }

    pub fn between(&mut self, low: i64, high: i64) -> i64 {
        low + self.below((high - low + 1) as usize) as i64
    }

    pub fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    pub fn pick<'a, T: ?Sized>(&mut self, items: &[&'a T]) -> &'a T {
        items[self.below(items.len())]
    }

    // No leading, trailing or doubled spaces, which ODF collapses by design.
    pub fn text(&mut self) -> String {
        const WORDS: [&str; 16] = [
            "alpha",
            "Beta",
            "42",
            "-7.5",
            "文档",
            "表格公式",
            "かな",
            "한글",
            "שלום",
            "عربي",
            "e\u{301}",
            "👩‍💻",
            "𠮷野",
            "a&b",
            "<tag>",
            "\"q\"'s",
        ];
        let words: Vec<_> = (0..1 + self.below(5)).map(|_| self.pick(&WORDS)).collect();
        words.join(" ")
    }

    pub fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len).map(|_| self.next() as u8).collect()
    }
}

// FNV-1a over the seed and the label, so targets sharing a seed get independent inputs.
pub fn mix(seed: u64, label: &str) -> u64 {
    digest(label.as_bytes()) ^ seed.wrapping_mul(0x2545_f491_4f6c_dd1d)
}

pub fn digest(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
    })
}
