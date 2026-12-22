use rustkmer::profile::{Histogram, ProfileError};

#[test]
fn profile_histogram_valid_input_and_statistics() {
    let histogram = Histogram::parse("0\t12\n1 0\n2\t7\n10 3\n").unwrap();
    assert_eq!(histogram.bins().len(), 4);
    assert_eq!(histogram.bins()[0].coverage, 0);
    assert_eq!(histogram.bins()[1].frequency, 0);
    let stats = histogram.statistics().unwrap();
    assert_eq!(stats.total_distinct, 22);
    assert_eq!(stats.total_kmers, 44);
    assert_eq!(stats.max_coverage, 10);
}

#[test]
fn profile_histogram_rejects_malformed_rows() {
    for input in [
        "1\n",
        "1 2 3\n",
        "x 2\n",
        "1 x\n",
        "1.5 2\n",
        "-1 2\n",
        "1 -2\n",
        "1 2\n\n3 4\n",
        "# comment\n",
    ] {
        assert!(Histogram::parse(input).is_err(), "accepted {input:?}");
    }
    assert!(matches!(
        Histogram::parse(""),
        Err(ProfileError::EmptyHistogram)
    ));
}

#[test]
fn profile_histogram_rejects_duplicate_and_decreasing_coverage() {
    assert!(matches!(
        Histogram::parse("1 2\n1 3\n"),
        Err(ProfileError::NonIncreasingCoverage { .. })
    ));
    assert!(matches!(
        Histogram::parse("2 2\n1 3\n"),
        Err(ProfileError::NonIncreasingCoverage { .. })
    ));
}

#[test]
fn profile_histogram_rejects_integer_overflow() {
    let too_large = "18446744073709551616 1\n";
    assert!(matches!(
        Histogram::parse(too_large),
        Err(ProfileError::InvalidInteger { column: 1, .. })
    ));
    let too_large = "1 18446744073709551616\n";
    assert!(matches!(
        Histogram::parse(too_large),
        Err(ProfileError::InvalidInteger { column: 2, .. })
    ));
}

#[test]
fn profile_histogram_detects_weighted_sum_overflow() {
    let input = format!("{} {}\n{} {}\n", u64::MAX - 1, u64::MAX, u64::MAX, u64::MAX);
    let histogram = Histogram::parse(&input).unwrap();
    assert!(matches!(
        histogram.statistics(),
        Err(ProfileError::StatisticsOverflow)
    ));
}
