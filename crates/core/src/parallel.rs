//! Shared band-parallelization helpers controlled by the `parallel` Cargo feature.

/// Returns the worker count to use for up to `max_items` independent items.
#[cfg(all(feature = "parallel", not(target_family = "wasm")))]
pub fn worker_count(max_items: usize) -> usize {
    std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(4)
        .clamp(2, 8)
        .min(max_items.max(1))
}

#[cfg(not(all(feature = "parallel", not(target_family = "wasm"))))]
pub fn worker_count(_max_items: usize) -> usize {
    1
}

/// Process `buf` in `align`-byte-aligned chunks, using scoped worker threads
/// when the `parallel` feature is enabled on native targets and `parallelize` is true.
pub fn for_each_aligned_chunk<F>(buf: &mut [u8], align: usize, parallelize: bool, f: F)
where
    F: Fn(&mut [u8]) + Sync,
{
    #[cfg(all(feature = "parallel", not(target_family = "wasm")))]
    if parallelize && !buf.is_empty() && align > 0 {
        let threads = worker_count(usize::MAX);
        if threads > 1
            && let Some(step) = threads.checked_mul(align)
            && let Some(chunk_bytes) = buf.len().div_ceil(step).checked_mul(align)
            && chunk_bytes > 0
        {
            let f = &f;
            std::thread::scope(|scope| {
                for chunk in buf.chunks_mut(chunk_bytes) {
                    scope.spawn(move || f(chunk));
                }
            });
            return;
        }
    }
    let _ = (align, parallelize);
    f(buf);
}

/// Process a `height`-row pixel buffer in horizontal bands, invoking
/// `f(first_row, band_bytes)`.
pub fn for_each_row_band<F>(
    buf: &mut [u8],
    height: usize,
    row_bytes: usize,
    parallelize: bool,
    f: F,
) where
    F: Fn(usize, &mut [u8]) + Sync,
{
    let total_bytes = height.saturating_mul(row_bytes).min(buf.len());
    let buf = &mut buf[..total_bytes];
    #[cfg(all(feature = "parallel", not(target_family = "wasm")))]
    if parallelize && height >= 2 && row_bytes > 0 {
        let threads = worker_count(height);
        if threads > 1 {
            let band_rows = height.div_ceil(threads).max(1);
            if let Some(band_bytes) = band_rows.checked_mul(row_bytes)
                && band_bytes > 0
            {
                let f = &f;
                std::thread::scope(|scope| {
                    for (band, chunk) in buf.chunks_mut(band_bytes).enumerate() {
                        let first_row = band * band_rows;
                        scope.spawn(move || f(first_row, chunk));
                    }
                });
                return;
            }
        }
    }
    let _ = (height, row_bytes, parallelize);
    f(0, buf);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligned_chunks_cover_every_byte_above_parallel_threshold() {
        let len = 1024 * 1024 + 16;
        let mut buf: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
        let expected: Vec<u8> = buf.iter().map(|b| b.wrapping_add(7)).collect();
        for_each_aligned_chunk(&mut buf, 16, true, |chunk| {
            for byte in chunk {
                *byte = byte.wrapping_add(7);
            }
        });
        assert_eq!(buf, expected);
    }

    #[test]
    fn row_bands_cover_non_multiple_heights_above_parallel_threshold() {
        let height = 515usize;
        let row_bytes = 2048usize;
        let mut buf = vec![0u8; height * row_bytes];
        for_each_row_band(&mut buf, height, row_bytes, true, |first_row, band| {
            for (local_row, row) in band.chunks_mut(row_bytes).enumerate() {
                let row_idx = first_row + local_row;
                for (col, byte) in row.iter_mut().enumerate() {
                    *byte = ((row_idx * 3 + col) & 0xff) as u8;
                }
            }
        });
        for row_idx in 0..height {
            let row = &buf[row_idx * row_bytes..(row_idx + 1) * row_bytes];
            for (col, &byte) in row.iter().enumerate() {
                assert_eq!(byte, ((row_idx * 3 + col) & 0xff) as u8);
            }
        }
    }
}
