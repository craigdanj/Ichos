//! Ed25519 signatures (RFC 8032) and the SHA-512 they're made with.
//!
//! Numbers modulo 2^255 - 19 are sixteen limbs of 16 bits, with room to spare in
//! each, as in TweetNaCl. That's simple rather than fast: a signature takes
//! well under a millisecond to check, once at start.

/// A number modulo 2^255 - 19.
type Fe = [i64; 16];
/// A point on the curve: X, Y, Z and T, with x = X/Z, y = Y/Z and xy = T/Z.
type Point = [Fe; 4];

const ZERO: Fe = [0; 16];
const ONE: Fe = {
    let mut one = [0; 16];
    one[0] = 1;
    one
};
/// The curve's d.
const D: Fe = [
    0x78a3, 0x1359, 0x4dca, 0x75eb, 0xd8ab, 0x4141, 0xa4d, 0x70, 0xe898, 0x7779, 0x4079, 0x8cc7,
    0xfe73, 0x2b6f, 0x6cee, 0x5203,
];
/// And twice that.
const D2: Fe = [
    0xf159, 0x26b2, 0x9b94, 0xebd6, 0xb156, 0x8283, 0x149a, 0xe0, 0xd130, 0xeef3, 0x80f2, 0x198e,
    0xfce7, 0x56df, 0xd9dc, 0x2406,
];
/// The base point.
const X: Fe = [
    0xd51a, 0x8f25, 0x2d60, 0xc956, 0xa7b2, 0x9525, 0xc760, 0x692c, 0xdc5c, 0xfdd6, 0xe231, 0xc0a4,
    0x53fe, 0xcd6e, 0x36d3, 0x2169,
];
/// Its y.
const Y: Fe = [
    0x6658, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666,
    0x6666, 0x6666, 0x6666, 0x6666,
];
/// The square root of -1.
const I: Fe = [
    0xa0b0, 0x4a0e, 0x1b27, 0xc4ee, 0xe478, 0xad2f, 0x1806, 0x2f43, 0xd7a7, 0x3dfb, 0x99, 0x2b4d,
    0xdf0b, 0x4fc1, 0x2480, 0x2b83,
];
/// How many points there are, lowest byte first.
const ORDER: [i64; 32] = [
    0xed, 0xd3, 0xf5, 0x5c, 0x1a, 0x63, 0x12, 0x58, 0xd6, 0x9c, 0xf7, 0xa2, 0xde, 0xf9, 0xde, 0x14,
    0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x10,
];

const START: [u64; 8] = [
    0x6a09_e667_f3bc_c908,
    0xbb67_ae85_84ca_a73b,
    0x3c6e_f372_fe94_f82b,
    0xa54f_f53a_5f1d_36f1,
    0x510e_527f_ade6_82d1,
    0x9b05_688c_2b3e_6c1f,
    0x1f83_d9ab_fb41_bd6b,
    0x5be0_cd19_137e_2179,
];
const ROUNDS: [u64; 80] = [
    0x428a_2f98_d728_ae22,
    0x7137_4491_23ef_65cd,
    0xb5c0_fbcf_ec4d_3b2f,
    0xe9b5_dba5_8189_dbbc,
    0x3956_c25b_f348_b538,
    0x59f1_11f1_b605_d019,
    0x923f_82a4_af19_4f9b,
    0xab1c_5ed5_da6d_8118,
    0xd807_aa98_a303_0242,
    0x1283_5b01_4570_6fbe,
    0x2431_85be_4ee4_b28c,
    0x550c_7dc3_d5ff_b4e2,
    0x72be_5d74_f27b_896f,
    0x80de_b1fe_3b16_96b1,
    0x9bdc_06a7_25c7_1235,
    0xc19b_f174_cf69_2694,
    0xe49b_69c1_9ef1_4ad2,
    0xefbe_4786_384f_25e3,
    0x0fc1_9dc6_8b8c_d5b5,
    0x240c_a1cc_77ac_9c65,
    0x2de9_2c6f_592b_0275,
    0x4a74_84aa_6ea6_e483,
    0x5cb0_a9dc_bd41_fbd4,
    0x76f9_88da_8311_53b5,
    0x983e_5152_ee66_dfab,
    0xa831_c66d_2db4_3210,
    0xb003_27c8_98fb_213f,
    0xbf59_7fc7_beef_0ee4,
    0xc6e0_0bf3_3da8_8fc2,
    0xd5a7_9147_930a_a725,
    0x06ca_6351_e003_826f,
    0x1429_2967_0a0e_6e70,
    0x27b7_0a85_46d2_2ffc,
    0x2e1b_2138_5c26_c926,
    0x4d2c_6dfc_5ac4_2aed,
    0x5338_0d13_9d95_b3df,
    0x650a_7354_8baf_63de,
    0x766a_0abb_3c77_b2a8,
    0x81c2_c92e_47ed_aee6,
    0x9272_2c85_1482_353b,
    0xa2bf_e8a1_4cf1_0364,
    0xa81a_664b_bc42_3001,
    0xc24b_8b70_d0f8_9791,
    0xc76c_51a3_0654_be30,
    0xd192_e819_d6ef_5218,
    0xd699_0624_5565_a910,
    0xf40e_3585_5771_202a,
    0x106a_a070_32bb_d1b8,
    0x19a4_c116_b8d2_d0c8,
    0x1e37_6c08_5141_ab53,
    0x2748_774c_df8e_eb99,
    0x34b0_bcb5_e19b_48a8,
    0x391c_0cb3_c5c9_5a63,
    0x4ed8_aa4a_e341_8acb,
    0x5b9c_ca4f_7763_e373,
    0x682e_6ff3_d6b2_b8a3,
    0x748f_82ee_5def_b2fc,
    0x78a5_636f_4317_2f60,
    0x84c8_7814_a1f0_ab72,
    0x8cc7_0208_1a64_39ec,
    0x90be_fffa_2363_1e28,
    0xa450_6ceb_de82_bde9,
    0xbef9_a3f7_b2c6_7915,
    0xc671_78f2_e372_532b,
    0xca27_3ece_ea26_619c,
    0xd186_b8c7_21c0_c207,
    0xeada_7dd6_cde0_eb1e,
    0xf57d_4f7f_ee6e_d178,
    0x06f0_67aa_7217_6fba,
    0x0a63_7dc5_a2c8_98a6,
    0x113f_9804_bef9_0dae,
    0x1b71_0b35_131c_471b,
    0x28db_77f5_2304_7d84,
    0x32ca_ab7b_40c7_2493,
    0x3c9e_be0a_15c9_bebc,
    0x431d_67c4_9c10_0d4c,
    0x4cc5_d4be_cb3e_42b6,
    0x597f_299c_fc65_7e2a,
    0x5fcb_6fab_3ad6_faec,
    0x6c44_198c_4a47_5817,
];

pub(crate) fn sha512(parts: &[&[u8]]) -> [u8; 64] {
    let mut data: Vec<u8> = parts.concat();
    let bits = data.len() as u128 * 8;
    data.push(0x80);
    while data.len() % 128 != 112 {
        data.push(0);
    }
    data.extend(bits.to_be_bytes());

    let mut h = START;
    for block in data.as_chunks::<128>().0 {
        let mut w = [0u64; 80];
        for (w, b) in w.iter_mut().zip(block.as_chunks::<8>().0) {
            *w = u64::from_be_bytes(*b);
        }
        for i in 16..80 {
            let (a, b) = (w[i - 15], w[i - 2]);
            let s0 = a.rotate_right(1) ^ a.rotate_right(8) ^ (a >> 7);
            let s1 = b.rotate_right(19) ^ b.rotate_right(61) ^ (b >> 6);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let mut v = h;
        for (k, w) in ROUNDS.iter().zip(&w) {
            let [a, b, c, d, e, f, g, last] = v;
            let s1 = e.rotate_right(14) ^ e.rotate_right(18) ^ e.rotate_right(41);
            let t1 = last
                .wrapping_add(s1)
                .wrapping_add((e & f) ^ (!e & g))
                .wrapping_add(*k)
                .wrapping_add(*w);
            let s0 = a.rotate_right(28) ^ a.rotate_right(34) ^ a.rotate_right(39);
            let t2 = s0.wrapping_add((a & b) ^ (a & c) ^ (b & c));
            v = [t1.wrapping_add(t2), a, b, c, d.wrapping_add(t1), e, f, g];
        }
        for (h, v) in h.iter_mut().zip(v) {
            *h = h.wrapping_add(v);
        }
    }
    let mut out = [0; 64];
    for (o, h) in out.as_chunks_mut::<8>().0.iter_mut().zip(h) {
        *o = h.to_be_bytes();
    }
    out
}

fn carry(o: &mut Fe) {
    for i in 0..16 {
        o[i] += 1 << 16;
        let c = o[i] >> 16;
        // what goes over the top comes back in 38 times: 2^256 is 38
        if i < 15 {
            o[i + 1] += c - 1;
        } else {
            o[0] += 38 * (c - 1);
        }
        o[i] -= c << 16;
    }
}

fn add(a: &Fe, b: &Fe) -> Fe {
    std::array::from_fn(|i| a[i] + b[i])
}

fn sub(a: &Fe, b: &Fe) -> Fe {
    std::array::from_fn(|i| a[i] - b[i])
}

fn mul(a: &Fe, b: &Fe) -> Fe {
    let mut t = [0i64; 31];
    for (i, a) in a.iter().enumerate() {
        for (j, b) in b.iter().enumerate() {
            t[i + j] += a * b;
        }
    }
    let mut o = std::array::from_fn(|i| t[i] + t.get(i + 16).map_or(0, |high| 38 * high));
    carry(&mut o);
    carry(&mut o);
    o
}

/// `a` to the power of 2^`bits` - 1 with some bits left out: the two powers that
/// are needed are of that kind.
fn power(a: &Fe, bits: u32, without: &[u32]) -> Fe {
    let mut o = *a;
    for bit in (0..bits - 1).rev() {
        o = mul(&o, &o);
        if !without.contains(&bit) {
            o = mul(&o, a);
        }
    }
    o
}

/// 1 / a: to the power of p - 2.
fn invert(a: &Fe) -> Fe {
    power(a, 255, &[2, 4])
}

/// To the power of (p - 5) / 8, for square roots.
fn root_power(a: &Fe) -> Fe {
    power(a, 252, &[1])
}

/// Swaps two numbers if `bit` is 1, in the same time either way.
fn swap_if(a: &mut Fe, b: &mut Fe, bit: i64) {
    for (a, b) in a.iter_mut().zip(b) {
        let t = -bit & (*a ^ *b);
        *a ^= t;
        *b ^= t;
    }
}

fn pack(n: &Fe) -> [u8; 32] {
    let mut t = *n;
    for _ in 0..3 {
        carry(&mut t);
    }
    // take p off, twice, where that doesn't go below 0
    for _ in 0..2 {
        let mut m = ZERO;
        m[0] = t[0] - 0xffed;
        for i in 1..16 {
            let limb = if i == 15 { 0x7fff } else { 0xffff };
            m[i] = t[i] - limb - ((m[i - 1] >> 16) & 1);
            m[i - 1] &= 0xffff;
        }
        let below = (m[15] >> 16) & 1;
        m[15] &= 0xffff;
        swap_if(&mut t, &mut m, 1 - below);
    }
    std::array::from_fn(|i| (t[i / 2] >> (8 * (i % 2))) as u8)
}

fn unpack(n: &[u8; 32]) -> Fe {
    let mut o: Fe = std::array::from_fn(|i| i64::from(n[2 * i]) + (i64::from(n[2 * i + 1]) << 8));
    // the top bit is x's sign
    o[15] &= 0x7fff;
    o
}

fn odd(a: &Fe) -> bool {
    pack(a)[0] & 1 == 1
}

fn add_points(p: &Point, q: &Point) -> Point {
    let a = mul(&sub(&p[1], &p[0]), &sub(&q[1], &q[0]));
    let b = mul(&add(&p[0], &p[1]), &add(&q[0], &q[1]));
    let c = mul(&mul(&p[3], &q[3]), &D2);
    let d = mul(&p[2], &q[2]);
    let d = add(&d, &d);
    let (e, f, g, h) = (sub(&b, &a), sub(&d, &c), add(&d, &c), add(&b, &a));
    [mul(&e, &f), mul(&h, &g), mul(&g, &f), mul(&e, &h)]
}

/// The point added to itself `n` times, in the same time for every `n`.
fn times(mut q: Point, n: &[u8; 32]) -> Point {
    let mut p = [ZERO, ONE, ONE, ZERO];
    for i in (0..256).rev() {
        let bit = i64::from((n[i / 8] >> (i % 8)) & 1);
        let swap = |p: &mut Point, q: &mut Point| {
            p.iter_mut().zip(q).for_each(|(p, q)| swap_if(p, q, bit));
        };
        swap(&mut p, &mut q);
        q = add_points(&q, &p);
        p = add_points(&p, &p);
        swap(&mut p, &mut q);
    }
    p
}

fn base() -> Point {
    [X, Y, ONE, mul(&X, &Y)]
}

fn pack_point(p: &Point) -> [u8; 32] {
    let z = invert(&p[2]);
    let (x, y) = (mul(&p[0], &z), mul(&p[1], &z));
    let mut out = pack(&y);
    out[31] ^= u8::from(odd(&x)) << 7;
    out
}

/// The point, turned to its negative. `None` if there's none like it.
fn unpack_negative(data: &[u8; 32]) -> Option<Point> {
    let y = unpack(data);
    let y2 = mul(&y, &y);
    let (num, den) = (sub(&y2, &ONE), add(&ONE, &mul(&y2, &D)));
    // x = sqrt(num / den) = num den^3 (num den^7)^((p-5)/8), or that times I
    let den3 = mul(&mul(&den, &den), &den);
    let den7 = mul(&mul(&den3, &den3), &den);
    let mut x = mul(&mul(&num, &den3), &root_power(&mul(&num, &den7)));
    let fits = |x: &Fe| pack(&mul(&mul(x, x), &den)) == pack(&num);
    if !fits(&x) {
        x = mul(&x, &I);
    }
    if !fits(&x) {
        return None;
    }
    if odd(&x) == (data[31] >> 7 == 1) {
        x = sub(&ZERO, &x);
    }
    Some([x, y, ONE, mul(&x, &y)])
}

/// A number of up to 64 bytes, modulo the order.
fn reduce(mut x: [i64; 64]) -> [u8; 32] {
    for i in (32..64).rev() {
        let mut c = 0;
        for j in i - 32..i - 12 {
            x[j] += c - 16 * x[i] * ORDER[j + 32 - i];
            c = (x[j] + 128) >> 8;
            x[j] -= c << 8;
        }
        x[i - 12] += c;
        x[i] = 0;
    }
    let mut c = 0;
    for j in 0..32 {
        x[j] += c - (x[31] >> 4) * ORDER[j];
        c = x[j] >> 8;
        x[j] &= 255;
    }
    for j in 0..32 {
        x[j] -= c * ORDER[j];
    }
    for i in 0..32 {
        x[i + 1] += x[i] >> 8;
        x[i] &= 255;
    }
    std::array::from_fn(|i| x[i] as u8)
}

fn hash_number(parts: &[&[u8]]) -> [u8; 32] {
    reduce(sha512(parts).map(i64::from))
}

/// The two halves a secret stands for: a number, and what makes signatures
/// differ.
fn expand(secret: &[u8; 32]) -> ([u8; 32], [u8; 32]) {
    let h = sha512(&[secret]);
    let mut number: [u8; 32] = std::array::from_fn(|i| h[i]);
    number[0] &= 248;
    number[31] = (number[31] & 127) | 64;
    (number, std::array::from_fn(|i| h[i + 32]))
}

/// The public key for 32 secret random bytes.
pub(crate) fn public_key(secret: &[u8; 32]) -> [u8; 32] {
    pack_point(&times(base(), &expand(secret).0))
}

pub(crate) fn sign(message: &[u8], secret: &[u8; 32]) -> [u8; 64] {
    let (number, prefix) = expand(secret);
    let public = public_key(secret);
    let r = hash_number(&[&prefix, message]);
    let point = pack_point(&times(base(), &r));
    let h = hash_number(&[&point, &public, message]);
    // r + h * number
    let mut s = [0i64; 64];
    for (s, r) in s.iter_mut().zip(r) {
        *s = r.into();
    }
    for i in 0..32 {
        for j in 0..32 {
            s[i + j] += i64::from(h[i]) * i64::from(number[j]);
        }
    }
    let s = reduce(s);
    std::array::from_fn(|i| if i < 32 { point[i] } else { s[i - 32] })
}

pub(crate) fn verify(message: &[u8], signature: &[u8; 64], public: &[u8; 32]) -> bool {
    let point: [u8; 32] = std::array::from_fn(|i| signature[i]);
    let s: [u8; 32] = std::array::from_fn(|i| signature[i + 32]);
    // each signature has one way to be written
    let below = s
        .iter()
        .rev()
        .map(|b| i64::from(*b))
        .lt(ORDER.iter().rev().copied());
    let Some(negative) = unpack_negative(public).filter(|_| below) else {
        return false;
    };
    let h = hash_number(&[&point, public, message]);
    let sum = add_points(&times(negative, &h), &times(base(), &s));
    pack_point(&sum) == point
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex<const N: usize>(s: &str) -> [u8; N] {
        assert_eq!(s.len(), N * 2);
        std::array::from_fn(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
    }

    /// Secret, public, message and signature, made with OpenSSL.
    const MADE: &[(&str, &str, &str, &str)] = &[
        (
            "ea412011d194e0cf044aad33ae8ce7b784395d20b290dddbad7046e7a9b498f3",
            "0a97448a485a4c1482bceb72a4bc0cd3290aac0195e7150ee1709baa0989dc3d",
            "",
            "bd168d2cd56f6e9ffae9f01917ff713725598bc38056e97b6cbfcb4af73c3a7eb6b7e93861512424a93741586919d69442c35c22f18c3ed507e836f4d00ba400",
        ),
        (
            "cb5d4844cb11e4d4644646311b5a887871ee9c30d5ad84261fdc63d60ab83230",
            "8de5c4aece688288d492e2fbe66140b8bdad0c2e4b1c54620efced736de91e23",
            "a",
            "7e097bf36e97663934bb863cb4efb48db7f916bfc0590ace360b20c7fccbe9a5657863d16377c7a15f03c92366fa1e2cb2191c12ecc197b76fc3d24a4ce20603",
        ),
        (
            "8447c1aca0631c7a464bed22765387c694d5a128c205b5944ff0b25e53c76f85",
            "f45d8c3d53aaf16c7f58cab215796a8ad8de1846b508f127fd834ad04b24d466",
            "product = us.loud\nname = Jane Doe\n",
            "01305e545d939d4324f4eb25896b79911daa2e9372c9f9a8f8fb813cc61b30f77ed5c5d2ab6f3c5f5d8a00d167a0e1f2994c359c4328fcd57feb56db412ea009",
        ),
        (
            "6eb5ed7eb5ba3777a5f49c56529b84ee87ad03d3716d1f98b37aa2e7e21c3ced",
            "072dad173d73fd8bcb6a0bf86c6e53ddc300a9c71edd084ea3b0682b5e24b84c",
            "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx",
            "a5ecd9ab37427d30939f37d6d957aa65a6621b8faca1c6cc58af4bd6b01b7f9e2c38a47fd9d2fbf67da0491dfc217de0af86493067dba27042cdfd8c0e9c2a03",
        ),
        (
            "b06e6b7c9723bb096c77abf102210c2a245c8c5108373254b2a0bf7ab895b905",
            "5e3ed2f9ca2f700c52e6cb51029da538f346975a01f4fbbb55056069f1e25a29",
            "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx",
            "c47c7007409d811b84a4408f4afde7549be9dea21d0bb6802bff7cbda3cf396eb4ec485762caf1968ffb199d9234d0e0b2400b0881ea15b70e40d94af2395909",
        ),
        (
            "e0f22a0928510dc7a1e47f7039f224af76bd9061352979fc6ec020f9c0e40488",
            "d7529c1797cc7944e80700d00b75271384391dd2094523a08ee8b31ea1043cc1",
            "yyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyy",
            "2f0825a0741b0f78294a2bf3857788f56633cefc27045fcd508a653c7427f8aa13e5b372a362180e70aa96992f42d9ba2a22f4b8c389b4998d3fd36035f9e804",
        ),
        (
            "da1623f8045ce976ac083833209dc65ef81d685796d3629ea437c28d4d9e7391",
            "1503d6f3980481f38acc71a509e7b5890b5102632c0b600e4cafbbb683b2ccda",
            "é ünï",
            "227c6e801ebd26af42dc18e274c65cf9e5ef5a0aea968663adb02745a598311d5b2841fb752a764186f8dcf9a630e12f3925fc42013c4c8a8587cddffa84bd00",
        ),
        (
            "d84829813a8676a1cbf357481bb4e9cf4876b28a1c6d64ac41d58264450777c0",
            "b0967e5df66f3677ab02d45ac72348ca2cf4a3e593354d9930a15b500ab8202c",
            "012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789",
            "ca156d5e53ad83ed704d45b7fc80005d6e2dba581ef1a68595b8dc8730eb4d8ca4b1b808ec9372fab757a376efd4c49069207a9dd3935a990e3945ca6b660b0d",
        ),
    ];

    #[test]
    fn hashes_as_the_standard_says() {
        let abc = "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a\
                   2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f";
        assert_eq!(sha512(&[b"a", b"bc"]), hex(abc));
        // lengths around a block's end all pad to whole blocks
        let long = [7u8; 300];
        let all: std::collections::HashSet<_> = (0..300).map(|n| sha512(&[&long[..n]])).collect();
        assert_eq!(all.len(), 300);
    }

    #[test]
    fn agrees_with_openssl() {
        assert!(MADE.len() > 5);
        for (secret, public, message, signature) in MADE {
            let (secret, public) = (hex(secret), hex(public));
            let signature = hex(signature);
            assert_eq!(public_key(&secret), public);
            assert_eq!(sign(message.as_bytes(), &secret), signature);
            assert!(verify(message.as_bytes(), &signature, &public));
        }
    }

    #[test]
    fn anything_changed_is_noticed() {
        let secret = [9; 32];
        let public = public_key(&secret);
        let signature = sign(b"message", &secret);
        assert!(verify(b"message", &signature, &public));
        assert!(!verify(b"messagE", &signature, &public));
        for i in 0..64 {
            let mut s = signature;
            s[i] ^= 1 << (i % 8);
            assert!(!verify(b"message", &s, &public), "byte {i}");
        }
        for i in 0..32 {
            let mut p = public;
            p[i] ^= 1 << (i % 8);
            assert!(!verify(b"message", &signature, &p), "byte {i}");
        }
        // the same signature with the order added to its number
        let mut s = signature;
        let mut c = 0;
        for i in 0..32 {
            c += i64::from(s[i + 32]) + ORDER[i];
            s[i + 32] = c as u8;
            c >>= 8;
        }
        assert!(c == 0 && !verify(b"message", &s, &public));
    }
}
