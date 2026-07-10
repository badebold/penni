pub fn format_mm_ss(seconds: f64) -> String {
    let total = seconds.floor().max(0.0) as u64;
    let minutes = total / 60;
    let secs = total % 60;
    format!("{minutes:02}:{secs:02}")
}
