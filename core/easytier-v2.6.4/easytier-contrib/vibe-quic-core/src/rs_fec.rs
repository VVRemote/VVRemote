//! Pure Rust GF(2^8) Systematic Reed-Solomon Erasure Codec (`0x11d` primitive polynomial)
//! with Branchless Split-Nibble SIMD (`x86_64` SSSE3 `_mm_shuffle_epi8` / `aarch64` NEON
//! `vtbl1q_u8` via `vqtbl1q_u8`), 64 KiB flat multiplication table fallback, 0-loss zero-alloc
//! top fast-path, in-place Scatter-Arena parity kernel (`PERF-R3-01`), and stack 256-bit bitmap
//! `(u8, [u64; 4])` `thread_local!` 4-slot LRU inverse-matrix cache (`FEC-R2-01`).

use std::cell::RefCell;
use std::sync::Arc;

use bytes::Bytes;
use once_cell::sync::Lazy;

const GF_POLY: u16 = 0x11d;
const INV_CACHE_SLOTS: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FecError {
    EmptyDataShards,
    UnequalShardLengths,
    TooManyTotalShards(usize),
    InsufficientSurvivingShards { available: usize, required: usize },
    SingularDecodeMatrix,
}

struct Gf256Tables {
    exp: [u8; 512],
    log: [u8; 256],
    nibble_lo: [[u8; 16]; 256],
    nibble_hi: [[u8; 16]; 256],
    mul_flat: Box<[[u8; 256]; 256]>,
}

static GF_TABLES: Lazy<Gf256Tables> = Lazy::new(|| {
    let (mut exp, mut log, mut x) = ([0u8; 512], [0u8; 256], 1u16);
    for i in 0..255 {
        exp[i] = x as u8;
        exp[i + 255] = x as u8;
        log[x as usize] = i as u8;
        x <<= 1;
        if (x & 0x100) != 0 {
            x ^= GF_POLY;
        }
    }
    exp[510] = exp[0];
    exp[511] = exp[1];

    let raw_mul = |a: u8, b: u8| -> u8 {
        if a == 0 || b == 0 {
            0
        } else {
            exp[(log[a as usize] as usize) + (log[b as usize] as usize)]
        }
    };

    let mut nibble_lo = [[0u8; 16]; 256];
    let mut nibble_hi = [[0u8; 16]; 256];
    let mut mul_flat = Box::new([[0u8; 256]; 256]);
    for c in 0..=255u8 {
        let ci = c as usize;
        for nib in 0..16u8 {
            nibble_lo[ci][nib as usize] = raw_mul(c, nib);
            nibble_hi[ci][nib as usize] = raw_mul(c, nib << 4);
        }
        for b in 0..=255u8 {
            let bi = b as usize;
            mul_flat[ci][bi] =
                nibble_lo[ci][(b & 0x0F) as usize] ^ nibble_hi[ci][(b >> 4) as usize];
        }
    }

    Gf256Tables {
        exp,
        log,
        nibble_lo,
        nibble_hi,
        mul_flat,
    }
});

#[inline]
fn gf_mul(a: u8, b: u8) -> u8 {
    GF_TABLES.mul_flat[a as usize][b as usize]
}

#[inline]
fn gf_inv(a: u8) -> Option<u8> {
    if a == 0 {
        None
    } else {
        let t = &*GF_TABLES;
        Some(t.exp[255 - (t.log[a as usize] as usize)])
    }
}

#[inline]
fn cauchy_parity_coeff(data_count: usize, parity_row_idx: usize, data_col_idx: usize) -> u8 {
    let (x, y) = ((data_count + parity_row_idx) as u8, data_col_idx as u8);
    gf_inv(x ^ y).expect("x_r and y_c disjoint")
}

/// Branchless 64 KiB flat-table scalar kernel (`dst[i] ^= mul_flat[coeff][src[i]]`).
#[inline]
pub(crate) fn gf_mul_add_flat_scalar(dst: &mut [u8], src: &[u8], coeff: u8) {
    debug_assert_eq!(dst.len(), src.len());
    if coeff == 0 {
        return;
    }
    if coeff == 1 {
        for (d, &s) in dst.iter_mut().zip(src.iter()) {
            *d ^= s;
        }
        return;
    }
    let row = &GF_TABLES.mul_flat[coeff as usize];
    for (d, &s) in dst.iter_mut().zip(src.iter()) {
        *d ^= row[s as usize];
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "ssse3")]
unsafe fn gf_mul_add_ssse3(dst: &mut [u8], src: &[u8], coeff: u8) {
    use core::arch::x86_64::{
        __m128i, _mm_and_si128, _mm_loadu_si128, _mm_set1_epi8, _mm_shuffle_epi8, _mm_srli_epi16,
        _mm_storeu_si128, _mm_xor_si128,
    };

    let len = dst.len().min(src.len());
    let t = &*GF_TABLES;
    let ci = coeff as usize;
    let tbl_lo = unsafe { _mm_loadu_si128(t.nibble_lo[ci].as_ptr().cast::<__m128i>()) };
    let tbl_hi = unsafe { _mm_loadu_si128(t.nibble_hi[ci].as_ptr().cast::<__m128i>()) };
    let mask_0f = _mm_set1_epi8(0x0F);

    let chunks16 = len / 16;
    let dst_ptr = dst.as_mut_ptr();
    let src_ptr = src.as_ptr();
    for i in 0..chunks16 {
        let off = i * 16;
        unsafe {
            let v_src = _mm_loadu_si128(src_ptr.add(off).cast::<__m128i>());
            let v_dst = _mm_loadu_si128(dst_ptr.add(off).cast::<__m128i>());
            let lo = _mm_and_si128(v_src, mask_0f);
            let hi = _mm_and_si128(_mm_srli_epi16(v_src, 4), mask_0f);
            let prod = _mm_xor_si128(_mm_shuffle_epi8(tbl_lo, lo), _mm_shuffle_epi8(tbl_hi, hi));
            _mm_storeu_si128(dst_ptr.add(off).cast::<__m128i>(), _mm_xor_si128(v_dst, prod));
        }
    }
    let tail_off = chunks16 * 16;
    if tail_off < len {
        let row = &t.mul_flat[ci];
        for (d, &s) in dst[tail_off..len].iter_mut().zip(src[tail_off..len].iter()) {
            *d ^= row[s as usize];
        }
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn gf_mul_add_neon(dst: &mut [u8], src: &[u8], coeff: u8) {
    use core::arch::aarch64::{
        vandq_u8, vdupq_n_u8, veorq_u8, vld1q_u8, vqtbl1q_u8 as vtbl1q_u8, vshrq_n_u8, vst1q_u8,
    };

    let len = dst.len().min(src.len());
    let t = &*GF_TABLES;
    let ci = coeff as usize;
    let tbl_lo = unsafe { vld1q_u8(t.nibble_lo[ci].as_ptr()) };
    let tbl_hi = unsafe { vld1q_u8(t.nibble_hi[ci].as_ptr()) };
    let mask_0f = vdupq_n_u8(0x0F);

    let chunks16 = len / 16;
    let dst_ptr = dst.as_mut_ptr();
    let src_ptr = src.as_ptr();
    for i in 0..chunks16 {
        let off = i * 16;
        unsafe {
            let v_src = vld1q_u8(src_ptr.add(off));
            let v_dst = vld1q_u8(dst_ptr.add(off));
            let lo = vandq_u8(v_src, mask_0f);
            let hi = vshrq_n_u8(v_src, 4);
            let prod = veorq_u8(vtbl1q_u8(tbl_lo, lo), vtbl1q_u8(tbl_hi, hi));
            vst1q_u8(dst_ptr.add(off), veorq_u8(v_dst, prod));
        }
    }
    let tail_off = chunks16 * 16;
    if tail_off < len {
        let row = &t.mul_flat[ci];
        for (d, &s) in dst[tail_off..len].iter_mut().zip(src[tail_off..len].iter()) {
            *d ^= row[s as usize];
        }
    }
}

#[inline]
pub(crate) fn gf_mul_add_slice(dst: &mut [u8], src: &[u8], coeff: u8) {
    if coeff == 0 {
        return;
    }
    if coeff == 1 {
        for (d, &s) in dst.iter_mut().zip(src.iter()) {
            *d ^= s;
        }
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if dst.len() >= 16 && std::arch::is_x86_feature_detected!("ssse3") {
            unsafe {
                gf_mul_add_ssse3(dst, src, coeff);
            }
            return;
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        if dst.len() >= 16 {
            unsafe {
                gf_mul_add_neon(dst, src, coeff);
            }
            return;
        }
    }
    gf_mul_add_flat_scalar(dst, src, coeff);
}

/// Zero-allocation in-place Scatter-Arena RS-FEC parity generator (`PERF-R3-01`):
/// `slice_arena` holds `(k + m) * shard_wire_stride` bytes where each shard begins with `hdr_len`
/// reserved header bytes followed by `s_stripe` payload bytes (parity payload regions pre-zeroed).
pub(crate) fn encode_systematic_parity_in_place_arena(
    slice_arena: &mut [u8],
    k: usize,
    m: usize,
    shard_wire_stride: usize,
    hdr_len: usize,
    s_stripe: usize,
) {
    if k == 0 || m == 0 || s_stripe == 0 {
        return;
    }
    assert!(
        k + m <= 255,
        "GF(2^8) RS-FEC requires data_count + parity_count <= 255"
    );
    debug_assert_eq!(slice_arena.len(), (k + m) * shard_wire_stride);
    let (data_region, parity_region) = slice_arena.split_at_mut(k * shard_wire_stride);
    for r in 0..m {
        let p_off = r * shard_wire_stride + hdr_len;
        let parity_out = &mut parity_region[p_off..p_off + s_stripe];
        for c in 0..k {
            let d_off = c * shard_wire_stride + hdr_len;
            let data_col = &data_region[d_off..d_off + s_stripe];
            gf_mul_add_slice(parity_out, data_col, cauchy_parity_coeff(k, r, c));
        }
    }
}

pub fn encode_systematic_parity(data_shards: &[&[u8]], parity_shards: &mut [Vec<u8>]) {
    let (k, m) = (data_shards.len(), parity_shards.len());
    if k == 0 || m == 0 {
        return;
    }
    let shard_len = data_shards[0].len();
    assert!(
        k + m <= 255,
        "GF(2^8) RS-FEC requires data_count + parity_count <= 255"
    );
    for d in data_shards {
        assert_eq!(d.len(), shard_len, "all data_shards must have identical length");
    }
    for (r, parity_out) in parity_shards.iter_mut().enumerate() {
        parity_out.clear();
        parity_out.resize(shard_len, 0);
        if shard_len == 0 {
            continue;
        }
        for (c, data_col) in data_shards.iter().enumerate() {
            gf_mul_add_slice(parity_out, data_col, cauchy_parity_coeff(k, r, c));
        }
    }
}

fn invert_gf256_matrix(mut mat: Vec<u8>, k: usize) -> Result<Arc<[u8]>, FecError> {
    let mut inv = vec![0u8; k * k];
    for i in 0..k {
        inv[i * k + i] = 1;
    }
    for col in 0..k {
        let mut pivot = col;
        while pivot < k && mat[pivot * k + col] == 0 {
            pivot += 1;
        }
        if pivot == k {
            return Err(FecError::SingularDecodeMatrix);
        }
        if pivot != col {
            for j in 0..k {
                mat.swap(col * k + j, pivot * k + j);
                inv.swap(col * k + j, pivot * k + j);
            }
        }
        let diag = mat[col * k + col];
        if diag != 1 {
            let scale = gf_inv(diag).ok_or(FecError::SingularDecodeMatrix)?;
            for j in 0..k {
                mat[col * k + j] = gf_mul(mat[col * k + j], scale);
                inv[col * k + j] = gf_mul(inv[col * k + j], scale);
            }
        }
        for row in 0..k {
            if row != col && mat[row * k + col] != 0 {
                let factor = mat[row * k + col];
                for j in 0..k {
                    mat[row * k + j] ^= gf_mul(factor, mat[col * k + j]);
                    inv[row * k + j] ^= gf_mul(factor, inv[col * k + j]);
                }
            }
        }
    }
    Ok(Arc::from(inv))
}

#[derive(Clone)]
struct InvMatrixCacheEntry {
    key: (u8, [u64; 4]),
    inv_mat: Arc<[u8]>,
}

struct InvMatrixLru4 {
    slots: Vec<InvMatrixCacheEntry>,
    hits: u64,
    misses: u64,
}

impl InvMatrixLru4 {
    fn new() -> Self {
        Self {
            slots: Vec::with_capacity(INV_CACHE_SLOTS),
            hits: 0,
            misses: 0,
        }
    }

    #[inline]
    fn build_bitmap_key(data_count: usize, surviving_rows: &[u8]) -> (u8, [u64; 4]) {
        let mut bitmap = [0u64; 4];
        for &r in surviving_rows {
            bitmap[(r >> 6) as usize] |= 1u64 << (r & 63);
        }
        (data_count as u8, bitmap)
    }

    fn get_or_compute(
        &mut self,
        data_count: usize,
        surviving_rows: &[u8],
    ) -> Result<Arc<[u8]>, FecError> {
        let key = Self::build_bitmap_key(data_count, surviving_rows);
        if let Some(pos) = self.slots.iter().position(|e| e.key == key) {
            self.hits += 1;
            let entry = self.slots.remove(pos);
            let inv = entry.inv_mat.clone();
            self.slots.push(entry);
            return Ok(inv);
        }
        self.misses += 1;
        let mut submat = vec![0u8; data_count * data_count];
        for (row_pos, &orig_u8) in surviving_rows.iter().enumerate() {
            let orig_row = orig_u8 as usize;
            if orig_row < data_count {
                submat[row_pos * data_count + orig_row] = 1;
            } else {
                let parity_idx = orig_row - data_count;
                for c in 0..data_count {
                    submat[row_pos * data_count + c] =
                        cauchy_parity_coeff(data_count, parity_idx, c);
                }
            }
        }
        let inv = invert_gf256_matrix(submat, data_count)?;
        if self.slots.len() >= INV_CACHE_SLOTS {
            self.slots.remove(0);
        }
        self.slots.push(InvMatrixCacheEntry {
            key,
            inv_mat: inv.clone(),
        });
        Ok(inv)
    }
}

thread_local! {
    static INV_MATRIX_CACHE: RefCell<InvMatrixLru4> = RefCell::new(InvMatrixLru4::new());
}

pub fn fec_inv_cache_stats_current_thread() -> (u64, u64) {
    INV_MATRIX_CACHE.with(|c| {
        let b = c.borrow();
        (b.hits, b.misses)
    })
}

fn reconstruct_generic<B: AsRef<[u8]>>(
    shards: &[Option<B>],
    data_count: usize,
) -> Result<Option<Vec<(usize, Vec<u8>)>>, FecError> {
    if data_count == 0 || shards.len() < data_count {
        return Err(FecError::EmptyDataShards);
    }
    if shards.len() > 255 {
        return Err(FecError::TooManyTotalShards(shards.len()));
    }

    let mut shard_len_opt: Option<usize> = None;
    let mut missing_arr = [0u8; 255];
    let mut missing_len = 0usize;
    for (idx, slot) in shards.iter().enumerate() {
        match slot {
            Some(buf) => {
                let len = buf.as_ref().len();
                match shard_len_opt {
                    None => shard_len_opt = Some(len),
                    Some(expected) if expected != len => return Err(FecError::UnequalShardLengths),
                    _ => {}
                }
            }
            None if idx < data_count => {
                missing_arr[missing_len] = idx as u8;
                missing_len += 1;
            }
            None => {}
        }
    }
    if missing_len == 0 {
        return Ok(None);
    }

    let mut surviving_arr = [0u8; 255];
    let mut surviving_len = 0usize;
    for (idx, slot) in shards.iter().enumerate() {
        if slot.is_some() {
            surviving_arr[surviving_len] = idx as u8;
            surviving_len += 1;
            if surviving_len == data_count {
                break;
            }
        }
    }
    if surviving_len < data_count {
        return Err(FecError::InsufficientSurvivingShards {
            available: surviving_len,
            required: data_count,
        });
    }

    let surviving_rows = &surviving_arr[..data_count];
    let shard_len = shard_len_opt.unwrap_or(0);
    let inv_mat =
        INV_MATRIX_CACHE.with(|c| c.borrow_mut().get_or_compute(data_count, surviving_rows))?;

    let mut recovered_pairs = Vec::with_capacity(missing_len);
    for &missing_u8 in &missing_arr[..missing_len] {
        let missing_idx = missing_u8 as usize;
        let mut recovered = vec![0u8; shard_len];
        let row_base = missing_idx * data_count;
        for (col, &orig_idx) in surviving_rows.iter().enumerate() {
            let src_slice = shards[orig_idx as usize].as_ref().unwrap().as_ref();
            gf_mul_add_slice(&mut recovered, src_slice, inv_mat[row_base + col]);
        }
        recovered_pairs.push((missing_idx, recovered));
    }
    Ok(Some(recovered_pairs))
}

pub fn reconstruct_systematic_data(
    shards: &mut [Option<Vec<u8>>],
    data_count: usize,
) -> Result<(), FecError> {
    if let Some(recovered) = reconstruct_generic(shards, data_count)? {
        for (idx, vec_buf) in recovered {
            shards[idx] = Some(vec_buf);
        }
    }
    Ok(())
}

pub fn reconstruct_systematic_bytes(
    shards: &mut [Option<Bytes>],
    data_count: usize,
) -> Result<(), FecError> {
    if let Some(recovered) = reconstruct_generic(shards, data_count)? {
        for (idx, vec_buf) in recovered {
            shards[idx] = Some(Bytes::from(vec_buf));
        }
    }
    Ok(())
}
