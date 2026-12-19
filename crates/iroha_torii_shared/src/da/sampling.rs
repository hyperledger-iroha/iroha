//! Shared sample count for application data availability.
pub use iroha_data_model::da::compute_sample_window;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sample_window_clamps_and_scales() {
        assert_eq!(compute_sample_window(0), 32);
        assert_eq!(compute_sample_window(1), 32);
        assert_eq!(compute_sample_window(64 * 1024 * 1024), 32);
        assert_eq!(compute_sample_window(65 * 1024 * 1024), 32);
        assert_eq!(compute_sample_window(1024 * 1024 * 1024 * 1024), 256);
    }
}
