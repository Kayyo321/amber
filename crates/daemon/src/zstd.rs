//! libzstd, for object payloads. Amber uses one encoding in v1: a single zstd frame at level 3.
//!
//! The foreign functions' contracts, which a verified build takes as axioms:
//! - `ZSTD_compressBound(n)` returns at least the size of any frame for `n` input bytes, when `n` is less
//!   than 2^31.
//! - `ZSTD_compress(dst, src, level)` reads `src`, writes at most `dst.len()` bytes at the start of `dst`,
//!   and returns how many, or a code for which `ZSTD_isError` is nonzero.
//! - `ZSTD_decompress(dst, src)` reads `src`, writes at most `dst.len()` bytes, and returns how many, or an
//!   error code. It never writes past `dst`, whatever `src` holds.
//! - `ZSTD_getFrameContentSize(src)` reads at most `src.len()` bytes.
//! - None keeps a pointer, allocates what it doesn't free, or touches other memory.

unsafe extern "C" {
    fn ZSTD_compressBound(size: usize) -> usize;
    fn ZSTD_compress(dst: &mut [u8], src: &[u8], level: i32) -> usize;
    fn ZSTD_decompress(dst: &mut [u8], src: &[u8]) -> usize;
    fn ZSTD_isError(code: usize) -> u32;
}

/// The one level that v1 uses, so identical bytes always get identical objects.
pub const LEVEL: i32 = 3;

/// The encoding's version, which the objects table records.
pub const ENCODING: i64 = 1;

pub fn compress(data: &[u8]) -> Result<Vec<u8>, ()> {
    if data.len() >= 1 << 31 {
        return Err(());
    }
    let bound = unsafe { ZSTD_compressBound(data.len()) };
    let mut out = vec![0u8; bound];
    let written = unsafe { ZSTD_compress(&mut out, data, LEVEL) };
    if unsafe { ZSTD_isError(written) } != 0 || written > out.len() {
        return Err(());
    }
    out.truncate(written);
    Ok(out)
}

/// Decompresses a frame that should hold exactly `expected` bytes. Anything else is an error, and the
/// output never grows past `expected`.
pub fn decompress(frame: &[u8], expected: usize) -> Result<Vec<u8>, ()> {
    // One byte more than expected, so a longer frame shows as an error instead of fitting.
    let mut out = vec![0u8; expected + 1];
    let written = unsafe { ZSTD_decompress(&mut out, frame) };
    if unsafe { ZSTD_isError(written) } != 0 || written != expected {
        return Err(());
    }
    out.truncate(written);
    Ok(out)
}
