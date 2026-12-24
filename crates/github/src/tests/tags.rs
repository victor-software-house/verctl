use std::time::Duration;

use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{
    NAME, OTHER, OWNER, PUBLISHED, TAG, annotated_tag, crab, existing_release, lightweight_tag,
    missing_tag, peeled_tag_object, repo, stable,
};
use crate::PackageUpload;

const NO_WAIT: [Duration; 4] = [Duration::ZERO; 4];

async fn reads_of_the_tag(server: &MockServer) -> usize {
    server.received_requests().await.unwrap().len()
}

#[tokio::test]
async fn the_tag_proof_reads_again_after_a_404() {
    let server = MockServer::start().await;
    missing_tag().up_to_n_times(1).mount(&server).await;
    lightweight_tag(PUBLISHED).mount(&server).await;
    crate::prove_tag_with(&crab(&server.uri()), &repo(), TAG, PUBLISHED, &NO_WAIT)
        .await
        .unwrap();
    assert_eq!(reads_of_the_tag(&server).await, 2);
}

#[tokio::test]
async fn the_tag_proof_fails_after_five_404s() {
    let server = MockServer::start().await;
    missing_tag().mount(&server).await;
    let error = crate::prove_tag_with(&crab(&server.uri()), &repo(), TAG, PUBLISHED, &NO_WAIT)
        .await
        .unwrap_err();
    insta::assert_snapshot!(format!("{error:#}"), @"GitHub serves no tag v1.0.0 after 5 reads, though its Release is published; rerun release to read the tag again");
    assert_eq!(reads_of_the_tag(&server).await, 5);
}

/// Any error but a 404 fails at once with one request per read.
#[tokio::test]
async fn the_tag_proof_fails_at_once_on_any_other_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/{OWNER}/{NAME}/git/ref/tags/{TAG}")))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    let error = crate::prove_tag_with(&crab(&server.uri()), &repo(), TAG, PUBLISHED, &NO_WAIT)
        .await
        .unwrap_err();
    assert!(
        format!("{error:#}").contains(&format!("read tag {TAG}")),
        "{error:#}"
    );
    assert_eq!(reads_of_the_tag(&server).await, 1);
}

#[tokio::test]
async fn the_tag_proof_fails_on_a_tag_at_another_commit() {
    let server = MockServer::start().await;
    lightweight_tag(OTHER).mount(&server).await;
    let error = crate::prove_tag_with(&crab(&server.uri()), &repo(), TAG, PUBLISHED, &NO_WAIT)
        .await
        .unwrap_err();
    insta::assert_snapshot!(format!("{error:#}"), @"tag v1.0.0 names bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb, not HEAD aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
}

#[tokio::test]
async fn annotated_tag_peels_to_the_commit() {
    let server = MockServer::start().await;
    existing_release().mount(&server).await;
    annotated_tag().mount(&server).await;
    peeled_tag_object(PUBLISHED).mount(&server).await;
    let url = crate::ensure_release_with(
        &crab(&server.uri()),
        &repo(),
        &stable(),
        PackageUpload::Shipped,
    )
    .await
    .unwrap();
    assert!(url.contains(TAG), "{url}");
}
