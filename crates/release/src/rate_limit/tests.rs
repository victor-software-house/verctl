use std::time::{Duration, UNIX_EPOCH};

use super::Bucket;

#[test]
fn publish_new_allows_five_then_paces_from_first_upload() {
    let buffer = Duration::from_secs(5);
    let t0 = UNIX_EPOCH + Duration::from_hours(500_000);
    let mut bucket = Bucket::publish_new();

    for i in 0..5_u64 {
        let at = t0 + Duration::from_secs(i * 15);
        assert_eq!(bucket.wait_before_publish(at, buffer), None);
        bucket.record_published(at);
    }

    let after_five = t0 + Duration::from_secs(75);
    assert_eq!(
        bucket.wait_before_publish(after_five, buffer),
        Some(Duration::from_secs(600 - 75 + 5))
    );

    let slot_six = t0 + Duration::from_secs(605);
    assert_eq!(bucket.wait_before_publish(slot_six, buffer), None);
    bucket.record_published(slot_six);

    assert_eq!(
        bucket.wait_before_publish(slot_six + Duration::from_secs(10), buffer),
        Some(Duration::from_secs(600 - 15 + 5))
    );
}

#[test]
fn publish_update_allows_thirty_then_paces_at_one_minute() {
    let buffer = Duration::from_secs(5);
    let t0 = UNIX_EPOCH + Duration::from_hours(500_000);
    let mut bucket = Bucket::publish_update();

    for _ in 0..30 {
        assert_eq!(bucket.wait_before_publish(t0, buffer), None);
        bucket.record_published(t0);
    }
    assert_eq!(
        bucket.wait_before_publish(t0 + Duration::from_secs(20), buffer),
        Some(Duration::from_secs(45))
    );
    assert_eq!(
        bucket.wait_before_publish(t0 + Duration::from_secs(65), buffer),
        None
    );
}

#[test]
fn sync_empty_aligns_bucket_to_authoritative_retry_time() {
    let buffer = Duration::from_secs(5);
    let t0 = UNIX_EPOCH + Duration::from_hours(500_000);
    let retry_at = t0 + Duration::from_secs(240);
    let mut bucket = Bucket::publish_new();

    bucket.sync_empty(retry_at);
    assert_eq!(
        bucket.wait_before_publish(t0, buffer),
        Some(Duration::from_secs(245))
    );
    assert_eq!(bucket.wait_before_publish(retry_at + buffer, buffer), None);
    bucket.record_published(retry_at + buffer);
    assert_eq!(
        bucket.wait_before_publish(retry_at + Duration::from_secs(10), buffer),
        Some(Duration::from_secs(595))
    );
}

#[test]
fn idle_bucket_refills_up_to_burst_cap() {
    let buffer = Duration::from_secs(5);
    let t0 = UNIX_EPOCH + Duration::from_hours(500_000);
    let mut bucket = Bucket::publish_new();
    for _ in 0..5 {
        bucket.record_published(t0);
    }
    let hours_later = t0 + Duration::from_secs(7_200);
    for _ in 0..5 {
        assert_eq!(bucket.wait_before_publish(hours_later, buffer), None);
        bucket.record_published(hours_later);
    }
    assert!(bucket.wait_before_publish(hours_later, buffer).is_some());
}
