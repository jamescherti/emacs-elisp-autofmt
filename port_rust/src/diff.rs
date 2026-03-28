/// Takes a data source & destination, returns the sub-range of `data_dst`
/// which is different from `data_src` and the length of the beginning and
/// end spans which match.
///
/// Returns `("", -1, -1)` when the buffers are a complete match.
#[must_use]
pub fn diff_range_calc<'a>(data_src: &str, data_dst: &'a str) -> (&'a str, i64, i64) {
    let data_len_min = data_src.len().min(data_dst.len());
    if data_dst.is_empty() {
        return (data_dst, 0, 0);
    }

    let src = data_src.as_bytes();
    let dst = data_dst.as_bytes();

    // Find first difference.
    let mut i: usize = 0;
    let mut found_mismatch = false;
    for index in 0..data_len_min {
        i = index;
        if src[index] != dst[index] {
            found_mismatch = true;
            break;
        }
    }

    // The buffers are a complete match.
    if !found_mismatch && data_src.len() == data_dst.len() {
        return ("", -1, -1);
    }

    let ofs_beg = if i > 0 { i - 1 } else { 0 };

    // Scan from end. Use signed arithmetic to match Python (which allows i to go to -1).
    let mut si = data_src.len() as isize - 1;
    let mut di = data_dst.len() as isize - 1;
    let iterations = data_len_min - ofs_beg;
    for _ in 0..iterations {
        if si < 0 || di < 0 {
            break;
        }
        if src[si as usize] != dst[di as usize] {
            break;
        }
        si -= 1;
        di -= 1;
    }
    // As if this was incremented each iteration.
    let ofs_end = (data_src.len() as isize - 1) - si;

    let end = data_dst.len() - ofs_end as usize;
    (&data_dst[ofs_beg..end], ofs_beg as i64, ofs_end as i64)
}
