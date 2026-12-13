use axum::http::StatusCode;

use crate::common::*;

#[cfg(feature = "test-helpers")]
#[tokio::test(flavor = "multi_thread")]
async fn ten_overview_requests_share_one_cache_walk() {
    let harness = TestApp::boot("overview-cache", Options::default());
    let (cookie, team) = harness.sign_in().await;
    let root = harness.dir.join("cache").join(&team);
    std::fs::create_dir_all(root.join("collections/ansible_collections/acme/tools"))
        .expect("collection dir");
    std::fs::create_dir_all(root.join("roles/common")).expect("role dir");
    std::fs::create_dir_all(root.join("tofu")).expect("tofu dir");
    std::fs::write(root.join("tofu/provider"), b"provider").expect("provider file");

    koreograf::reset_cache_walks_for_test(&team);
    for _ in 0..10 {
        let (status, body, _) = call_cookie(
            &harness.app,
            "GET",
            "/api/v1/overview",
            Some(&cookie),
            Some(&team),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    assert!(
        koreograf::cache_walks_for_test(&team) <= 1,
        "the overview walked the cache more than once"
    );
}
