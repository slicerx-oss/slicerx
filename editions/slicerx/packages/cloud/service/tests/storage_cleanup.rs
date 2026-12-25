// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
//! The purge pass against a stand-in for `PostgREST` and Storage: the files of
//! deleted listings and creator pages, queued in `storage_cleanup`, go.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sx_cloud::{SupabaseBackend, worker};

const LISTING: &str = "11111111-1111-4111-8111-111111111111";
const KEPT: &str = "22222222-2222-4222-8222-222222222222";
const RV: &str = "00000000-0000-4000-8000-0000000000a1";

#[derive(Default)]
struct Project {
    /// Files as `<bucket>/<path>`.
    files: BTreeSet<String>,
    /// `storage_cleanup` by id: bucket, prefix and whether `done_at` is set.
    queue: BTreeMap<i64, (String, String, bool)>,
    /// A bucket whose deletes fail.
    broken: Option<&'static str>,
}

type Shared = Arc<Mutex<Project>>;

fn param(uri: &Uri, name: &str) -> Option<String> {
    uri.query()?
        .split('&')
        .find_map(|kv| kv.strip_prefix(&format!("{name}=")).map(str::to_owned))
}

/// One folder level, as Storage lists it: files with an id, folders without, by name.
fn list(p: &Project, bucket: &str, body: &Value) -> Value {
    let dir = format!("{bucket}/{}/", body["prefix"].as_str().unwrap());
    let mut names = BTreeMap::new();
    for rest in p.files.iter().filter_map(|f| f.strip_prefix(&dir)) {
        let (name, folder) = rest.split_once('/').map_or((rest, false), |(d, _)| (d, true));
        names.insert(name.to_owned(), folder);
    }
    let skip = usize::try_from(body["offset"].as_u64().unwrap_or(0)).unwrap();
    let take = usize::try_from(body["limit"].as_u64().unwrap_or(100)).unwrap();
    names
        .into_iter()
        .skip(skip)
        .take(take)
        .map(|(n, folder)| json!({ "name": n, "id": if folder { Value::Null } else { json!("x") } }))
        .collect()
}

async fn answer(State(p): State<Shared>, method: Method, uri: Uri, body: Bytes) -> Response {
    let mut p = p.lock().unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let path = uri.path().to_owned();
    if path == "/rest/v1/rpc/purge_due_accounts" {
        return axum::Json(json!([])).into_response();
    }
    if path == "/rest/v1/storage_cleanup" {
        if method == Method::PATCH {
            let id: i64 = param(&uri, "id").unwrap()[3..].parse().unwrap();
            assert!(!body["done_at"].is_null());
            p.queue.get_mut(&id).unwrap().2 = true;
            return StatusCode::NO_CONTENT.into_response();
        }
        assert_eq!(param(&uri, "done_at").as_deref(), Some("is.null"));
        let after: i64 = param(&uri, "id").map_or(0, |v| v[3..].parse().unwrap());
        let limit: usize = param(&uri, "limit").unwrap().parse().unwrap();
        let rows: Vec<Value> = p
            .queue
            .iter()
            .filter(|(id, q)| **id > after && !q.2)
            .take(limit)
            .map(|(id, q)| json!({ "id": id, "bucket": q.0, "prefix": q.1 }))
            .collect();
        return axum::Json(rows).into_response();
    }
    if let Some(bucket) = path.strip_prefix("/storage/v1/object/list/") {
        return axum::Json(list(&p, bucket, &body)).into_response();
    }
    if let (Method::DELETE, Some(bucket)) = (method, path.strip_prefix("/storage/v1/object/")) {
        if p.broken == Some(bucket) {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
        for f in body["prefixes"].as_array().unwrap() {
            p.files.remove(&format!("{bucket}/{}", f.as_str().unwrap()));
        }
        return axum::Json(json!([])).into_response();
    }
    StatusCode::NOT_FOUND.into_response()
}

async fn project(files: &[String], queue: &[(&str, &str)]) -> (Shared, SupabaseBackend) {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let shared = Shared::default();
    {
        let mut p = shared.lock().unwrap();
        p.files = files.iter().cloned().collect();
        for (i, (bucket, prefix)) in (1..).zip(queue) {
            p.queue
                .insert(i, ((*bucket).to_owned(), (*prefix).to_owned(), false));
        }
    }
    let app = Router::new().fallback(answer).with_state(shared.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let backend = SupabaseBackend::new(&url, "sb_secret_test").unwrap();
    (shared, backend)
}

#[tokio::test]
async fn a_purge_removes_the_files_of_deleted_listings_and_creator_pages() {
    let listing = format!("{LISTING}/");
    let page = format!("{RV}/");
    let kept = format!("listing-files/{KEPT}/v1/hook.sx3mf");
    let mut files = vec![
        format!("uploads-quarantine/{LISTING}/v2/hook.stl"),
        format!("listing-files/{LISTING}/v1/hook.sx3mf"),
        format!("listing-files/{LISTING}/v1/preview.png"),
        kept.clone(),
    ];
    // More images than Storage lists in one page.
    files.extend((0..1001).map(|n| format!("creator-media/{RV}/cover-{n:04}.png")));
    let queue = [
        ("uploads-quarantine", listing.as_str()),
        ("listing-files", listing.as_str()),
        ("creator-media", page.as_str()),
    ];
    let (shared, backend) = project(&files, &queue).await;
    worker::purge_once(&backend).await.unwrap();
    let p = shared.lock().unwrap();
    assert_eq!(p.files.iter().collect::<Vec<_>>(), [&kept]);
    assert!(
        p.queue.values().all(|q| q.2),
        "every row has done_at: {:?}",
        p.queue
    );
}

#[tokio::test]
async fn files_that_could_not_be_removed_stay_queued_and_hold_nothing_else_up() {
    let listing = format!("{LISTING}/");
    let files = [
        format!("uploads-quarantine/{LISTING}/v1/hook.stl"),
        format!("listing-files/{LISTING}/v1/hook.sx3mf"),
    ];
    let queue = [
        ("uploads-quarantine", listing.as_str()),
        ("listing-files", listing.as_str()),
        // Never a whole bucket.
        ("listing-files", "/"),
    ];
    let (shared, backend) = project(&files, &queue).await;
    shared.lock().unwrap().broken = Some("uploads-quarantine");
    assert!(worker::purge_once(&backend).await.is_err());
    let p = shared.lock().unwrap();
    assert_eq!(p.files.iter().collect::<Vec<_>>(), [&files[0]]);
    assert_eq!(
        p.queue.values().map(|q| q.2).collect::<Vec<_>>(),
        [false, true, false]
    );
}
