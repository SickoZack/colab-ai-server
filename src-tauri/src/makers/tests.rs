//! Services of pictures and films nobody has ever seen, each with its own words: found, asked and corrected by the app alone.

use super::way::{Photo, Wish};
use super::*;
use crate::pretend::{service, Asked, Reply, Service};
use crate::providers::look::look;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use std::sync::atomic::{AtomicUsize, Ordering};

fn png() -> Vec<u8> { [b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x05\x50\0\0\x03\0".as_slice(), &[7; 80]].concat() }
fn film() -> Vec<u8> { [b"\0\0\0\x18ftypisom\0\0\0\0isom".as_slice(), &[1; 90]].concat() }
fn no(code: u16, why: &str) -> Reply { (code, json!({ "error": { "message": why } })).into() }
fn nothing() -> Reply { Reply(404, "text/html", b"<h1>404</h1>".to_vec()) }
fn photo() -> Photo { Photo { mime: "image/png".into(), b64: STANDARD.encode(png()) } }
fn picture() -> Wish { Wish { prompt: "un faro".into(), ratio: "16:9".into(), tier: "1K".into(), w: 1360, h: 768, n: 1, ..Default::default() } }
fn movie() -> Wish { Wish { video: true, prompt: "un faro".into(), ratio: "16:9".into(), tier: "720p".into(), w: 1280, h: 720, seconds: 6, n: 1, ..Default::default() } }

/// As when the user adds it: only an address and a key.
async fn found(s: &Service, key: &str) -> Shelf {
    let http = media::web();
    let l = look(&http, &s.url, key).await.unwrap();
    stock(&http, &s.url, key, Some(&l), false).await.unwrap()
}
fn order(pid: &str, s: &Shelf, video: bool, key: &str) -> Order {
    let maker = s.makers.iter().find(|m| m.video == video).cloned().expect("nobody makes it");
    Order { pid: pid.into(), provider: "Prova".into(), base: s.base.clone(), key: key.into(), maker, ways: s.ways.clone() }
}
async fn ask(o: &Order, w: &Wish) -> Result<Vec<Made>, String> { make(&media::web(), o, w, &|_| {}).await.map(|x| x.0) }
/// The requests that were not a try with nothing in it.
fn real(s: &Service) -> Vec<Asked> { s.seen.lock().unwrap().iter().filter(|q| q.method == "POST" && !(q.json()["prompt"] == 0 || q.json()["messages"] == "-" || q.json()["model"] == "-")).cloned().collect() }

/// It publishes the description of its API, with words all its own; the model is in the address and the file comes as it is.
#[tokio::test]
async fn one_that_describes_itself() {
    let spec = json!({ "openapi": "3.0.0", "info": {}, "servers": [{ "url": "/v3" }], "paths": {
        "/studio/{engine}/image": { "post": { "summary": "Draw", "requestBody": { "content": { "application/json": { "schema": { "type": "object", "required": ["description", "tone"], "properties": {
            "description": { "type": "string" }, "tone": { "type": "string", "enum": ["warm", "cold"] }, "frame_ratio": { "type": "string", "enum": ["1:1", "3:2"] }, "copies": { "type": "integer" },
            "reference_photos": { "type": "array", "maxItems": 2, "items": { "type": "object", "properties": { "source": { "type": "object", "properties": { "url": { "type": "string" } } } } } } } } } } } } } } });
    let s = service(move |q, _| match q.line().as_str() {
        "GET /openapi.json" => spec.clone().into(),
        "GET /v1/models" => json!({ "data": [{ "id": "fiamma-2", "output_types": ["image"] }, { "id": "fiamma-parla", "type": "chat" }] }).into(),
        "POST /v1/chat/completions" => no(400, "bad"),
        "POST /v3/studio/fiamma-2/image" if q.head("authorization") == "Bearer k" => Reply(200, "image/png", png()),
        _ => nothing(),
    }).await;
    let shelf = found(&s, "k").await;
    let o = order("fiamma", &shelf, false, "k");
    let r = ask(&o, &Wish { photos: vec![photo()], ..picture() }).await.unwrap();
    assert_eq!((r.len(), r[0].ext, media::sides(&r[0].bytes)), (1, "png", Some((1360, 768))));
    let sent = real(&s);
    assert_eq!(sent.len(), 1, "it was right at the first try");
    assert_eq!(sent[0].json(), json!({ "description": "un faro", "tone": "warm", "frame_ratio": "3:2", "reference_photos": [{ "source": { "url": photo().url() } }] }));
}

/// It describes nothing: the usual words are corrected by its refusals, and the next time they are right at once.
#[tokio::test]
async fn one_that_only_refuses() {
    crate::providers::init(&std::env::temp_dir().join(format!("daemon-makers-{}", std::process::id())));
    let s = service(|q, me| { let b = q.json(); match q.line().as_str() {
        "GET /v1/models" => json!({ "data": [{ "id": "sasso-image-1" }] }).into(),
        "POST /v1/chat/completions" => no(400, "bad"),
        "POST /v1/images/generations" if b["prompt"] == 0 => no(400, "prompt must be a string"),
        "POST /v1/images/generations" if !b["seed"].is_null() => no(400, "Unknown parameter: 'seed'."),
        "POST /v1/images/generations" if !["1024x1024", "1792x1024", "1024x1792"].contains(&b["size"].as_str().unwrap_or("")) => no(400, "Invalid value: '1360x768'. Supported values are: '1024x1024', '1792x1024', and '1024x1792'."),
        "POST /v1/images/generations" => json!({ "created": 1, "data": [{ "url": format!("{me}/files/a.png") }], "usage": { "cost": 0.04 } }).into(),
        "GET /files/a.png" => Reply(200, "image/png", png()),
        _ => nothing(),
    } }).await;
    let shelf = found(&s, "k").await;
    keep("sasso", |x| *x = shelf.clone());
    let w = Wish { seed: Some(5), ..picture() };
    let (r, cost) = make(&media::web(), &order("sasso", &shelf, false, "k"), &w, &|_| {}).await.unwrap();
    assert_eq!((r.len(), cost, real(&s).len()), (1, Some(0.04), 3));
    assert_eq!(real(&s).last().unwrap().json(), json!({ "model": "sasso-image-1", "prompt": "un faro", "size": "1792x1024" }));
    // what it learned stays, and the page shows only the sizes there are
    let after = super::shelf("sasso", &s.url).unwrap();
    let o = order("sasso", &after, false, "k");
    ask(&o, &w).await.unwrap();
    assert_eq!(real(&s).len(), 4, "right at the first try");
    let known = &o.maker.known[&o.maker.good];
    assert_eq!(Limits::of_way(&o.ways[0], known).sizes, ["1024x1024", "1792x1024", "1024x1792"]);
}

/// A film is a job: it is followed at an address the answer does not tell, in words of its own, and the file wants the key.
#[tokio::test]
async fn one_that_makes_films_slowly() {
    let looks = AtomicUsize::new(0);
    let s = service(move |q, me| { let b = q.json(); match q.line().as_str() {
        "GET /api/v2/models" => json!({ "models": [{ "name": "corrente-video", "task": "text-to-video" }, { "name": "corrente-chat", "task": "text-generation" }] }).into(),
        "POST /api/v2/chat/completions" => no(400, "bad"),
        "POST /api/v2/video/generate" if q.head("authorization") != "Bearer k" => no(401, "no key"),
        "POST /api/v2/video/generate" if b["prompt"] == 0 => (422, json!({ "detail": [{ "loc": ["body", "prompt"], "msg": "must be a string" }] })).into(),
        "POST /api/v2/video/generate" if b["duration"] != "5" && b["duration"] != "10" => (422, json!({ "detail": [{ "loc": ["body", "duration"], "msg": "Input should be '5' or '10'", "type": "literal_error", "ctx": { "expected": "'5' or '10'" } }, { "loc": ["body", "resolution"], "msg": "Extra inputs are not permitted", "type": "extra_forbidden" }] })).into(),
        "POST /api/v2/video/generate" => json!({ "code": 0, "data": { "task_id": "t-1", "task_status": "submitted" } }).into(),
        "GET /api/v2/tasks/t-1" => match looks.fetch_add(1, Ordering::SeqCst) {
            0 => json!({ "data": { "task_status": "processing", "progress": 30 } }).into(),
            1 => json!({ "data": { "task_status": "processing", "progress": 80 } }).into(),
            _ => json!({ "data": { "task_status": "succeed", "task_result": { "videos": [{ "url": format!("{me}/f/1"), "cover_url": format!("{me}/f/1.png") }] } } }).into(),
        },
        "GET /f/1" if q.head("authorization") == "Bearer k" => Reply(200, "application/octet-stream", film()),
        "GET /f/1" => no(401, "no"),
        _ => nothing(),
    } }).await;
    // the site was typed with the path of its API
    let mut s = s;
    s.url = format!("{}/api/v2", s.url);
    let shelf = found(&s, "k").await;
    let seen = std::sync::Mutex::new(vec![]);
    let tell = |x: Step| if let Step::Waiting(p) = x { seen.lock().unwrap().push(p) };
    let (r, _) = make(&media::web(), &order("corrente", &shelf, true, "k"), &movie(), &tell).await.unwrap();
    assert_eq!((r.len(), r[0].ext, r[0].video), (1, "mp4", true));
    assert_eq!(*seen.lock().unwrap(), [Some(30.0), Some(80.0)]);
    assert_eq!(real(&s).last().unwrap().json(), json!({ "model": "corrente-video", "prompt": "un faro", "aspect_ratio": "16:9", "duration": "5" }));
}

/// Pictures come out of its chat, and the key is shown in a way of its own.
#[tokio::test]
async fn one_that_draws_while_it_talks() {
    let s = service(|q, _| { let b = q.json(); match q.line().as_str() {
        _ if q.head("x-api-key") != "k" => no(401, "missing key"),
        "GET /v1/models" => json!([{ "id": "muto-1", "architecture": { "output_modalities": ["text", "image"] } }]).into(),
        "POST /v1/chat/completions" if b["messages"] == "-" => no(400, "bad"),
        "POST /v1/chat/completions" if !b["image_config"].is_null() => no(400, "Unrecognized request argument supplied: image_config"),
        "POST /v1/chat/completions" => json!({ "choices": [{ "message": { "content": "Ecco", "images": [{ "type": "image_url", "image_url": { "url": photo().url() } }] } }] }).into(),
        _ => nothing(),
    } }).await;
    let shelf = found(&s, "k").await;
    let r = ask(&order("muto", &shelf, false, "k"), &Wish { photos: vec![photo()], ..picture() }).await.unwrap();
    assert_eq!(r.len(), 1);
    let sent = real(&s).last().unwrap().json();
    assert_eq!(sent["messages"], json!([{ "role": "user", "content": [{ "type": "image_url", "image_url": { "url": photo().url() } }, { "type": "text", "text": "un faro" }] }]));
}

/// A photo to change is offered in one form after the other, until one is read.
#[tokio::test]
async fn one_that_reads_photos_in_one_form_only() {
    let s = service(|q, _| { let b = q.json(); match q.line().as_str() {
        "GET /v1/models" => json!({ "data": [{ "id": "vento-image" }] }).into(),
        "POST /v1/chat/completions" => no(400, "bad"),
        "POST /v1/images/generations" | "POST /v1/images/edits" if b["prompt"] == 0 => no(400, "bad prompt"),
        "POST /v1/images/edits" if !b["size"].is_null() => no(400, "size is not supported for edits"),
        "POST /v1/images/edits" if !b["image"].is_array() => (400, json!({ "message": "image is required", "param": "image" })).into(),
        "POST /v1/images/edits" => json!({ "images": [STANDARD.encode(png())] }).into(),
        _ => nothing(),
    } }).await;
    let shelf = found(&s, "k").await;
    assert_eq!(ask(&order("vento", &shelf, false, "k"), &Wish { photos: vec![photo()], ..picture() }).await.unwrap().len(), 1);
    let sent = real(&s).last().unwrap().json();
    assert_eq!((&sent["image"], &sent["images"], &sent["size"]), (&json!([photo().url()]), &Value::Null, &Value::Null));
}

/// Only pictures and films, nobody to talk to: a place for each model, described in the guide in YAML; the key goes in a header
/// of its own, the photos have a word each, and the job is found by its number after a "?".
#[tokio::test]
async fn one_that_only_draws() {
    const PAPER: &str = r##"# made by a program
openapi: 3.1.0
info: { title: Forgia }
servers:
  - url: SITE
components:
  securitySchemes: { Chiave: { type: apiKey, in: header, name: X-Forgia-Key } }
  schemas:
    Parole:
      type: object
      required: [prompt, mode]
      properties:
        mode: { type: string, const: words }
        prompt: { type: string }
        length: { type: integer, enum: [4, 8] }
    Foto:
      type: object
      required: [prompt, mode, frames]
      properties:
        mode: { type: string, const: photo }
        prompt: { type: string }
        length: { type: integer, enum: [4, 8] }
        frames: { type: array, items: { type: object, required: [src, place], properties: { src: { type: string }, place: { type: string, enum: [start, end] } } } }
    Film: { type: object, required: [video], properties: { prompt: { type: string }, video: { type: string } } }
paths:
  /v1/credits: { get: { responses: {} } }
  /v1/get_result: { get: { parameters: [{ name: id, in: query, required: true, schema: { type: string } }] } }
  /v1/forgia-2-image-pro:
    post: &disegna
      summary: Draws an image
      requestBody:
        content:
          application/json:
            schema:
              type: object
              required: [prompt]
              properties:
                prompt: { type: string }
                input_image: { anyOf: [{ type: string }, { type: "null" }] }
                input_image_2: { type: string }
                shape: { type: string, enum: ["1:1", "16:9"] }
  /v1/forgia-2-image-flash: { post: *disegna }
  /v1/forgia-image-tools/erase: { post: *disegna }
  /v1/forgia-1-video:
    post:
      requestBody: { content: { application/json: { schema: { oneOf: [{ $ref: "#/components/schemas/Parole" }, { $ref: "#/components/schemas/Foto" }, { $ref: "#/components/schemas/Film" }] } } } }
"##;
    let looks = AtomicUsize::new(0);
    let s = service(move |q, me| { let good = q.head("x-forgia-key") == "k"; match q.line().as_str() {
        "GET /docs/openapi.yaml" => Reply(200, "text/yaml", PAPER.replace("SITE", me).into_bytes()),
        l if l.starts_with("GET /docs") || !q.path.starts_with("/v1/") => nothing(),
        _ if !good => no(403, "Not authenticated"),
        "GET /v1/credits" => json!({ "credits": 12.5 }).into(),
        "POST /v1/forgia-2-image-pro" | "POST /v1/forgia-1-video" => json!({ "id": "g/1", "cost": 4 }).into(),
        "GET /v1/get_result" if q.query != "id=g%2F1" => no(422, "id"),
        "GET /v1/get_result" => match looks.fetch_add(1, Ordering::SeqCst) % 2 { 0 => json!({ "id": "g/1", "status": "Pending" }).into(), n => json!({ "id": "g/1", "status": "Ready", "result": { "sample": format!("{me}/{}", if n > 0 { "f" } else { "g" }) } }).into() },
        _ => nothing(),
    } }).await;
    let http = media::web();
    assert!(look(&http, &s.url, "sbagliata").await.err().unwrap().contains("non ha accettato la chiave"));
    let l = look(&http, &s.url, "k").await.unwrap();
    assert_eq!((l.names.len(), l.key, l.sign.as_str()), (0, Some(true), "@x-forgia-key"));
    let shelf = stock(&http, &s.url, "k", Some(&l), true).await.unwrap();
    let mut names: Vec<&str> = shelf.makers.iter().map(|m| m.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["Forgia 1 Video", "Forgia 2 Image Flash", "Forgia 2 Image Pro"]);
    let of = |id: &str| Order { maker: shelf.makers.iter().find(|m| m.id == id).unwrap().clone(), ..order("forgia", &shelf, false, "k") };
    // the file is not there: only the requests count here
    let _ = ask(&of("forgia-2-image-pro"), &Wish { photos: vec![photo(), Photo { b64: "QUJD".into(), ..photo() }], ..picture() }).await;
    let _ = ask(&of("forgia-1-video"), &movie()).await;
    let _ = ask(&of("forgia-1-video"), &Wish { photos: vec![photo()], last: Some(photo()), ..movie() }).await;
    let sent: Vec<Value> = real(&s).iter().map(Asked::json).collect();
    assert_eq!(sent, [json!({ "prompt": "un faro", "input_image": photo().url(), "input_image_2": "data:image/png;base64,QUJD", "shape": "16:9" }),
        json!({ "mode": "words", "prompt": "un faro", "length": 4 }),
        json!({ "mode": "photo", "prompt": "un faro", "length": 4, "frames": [{ "src": photo().url(), "place": "start" }, { "src": photo().url(), "place": "end" }] })]);
}

/// Its guide has an index for programs and a page for each model: read page after page. A header is wanted at every question.
#[tokio::test]
async fn one_that_is_only_in_its_guide() {
    fn page(model: &str, props: Value, must: Value) -> String {
        let spec = json!({ "openapi": "3.0.1", "info": {}, "paths": { "/api/v1/jobs/createTask": { "post": { "summary": format!("{model} image"), "parameters": [{ "in": "header", "name": "X-Edition", "required": true, "schema": { "type": "string", "default": "2026-01" } }], "requestBody": { "content": { "application/json": { "schema": { "type": "object", "required": ["model", "input"], "properties": { "model": { "type": "string", "enum": [model] }, "callback": { "type": "string" }, "input": { "type": "object", "required": must, "properties": props } } } } } } } } } });
        format!("# {model}\n\nSome words.\n\n````json\n{spec}\n````\n")
    }
    let s = service(|q, me| match q.line().as_str() {
        "GET /llms.txt" => Reply(200, "text/plain", format!("# Porto\n- Image Models [Onda 5 words]({me}/market/onda/5-text-to-image.md): Draws\n- [Onda 5 photos](/market/onda/5-image-to-image.md)\n- [Chat](/chat.md)\n- [Onda vector image](/market/onda/vector.md)\n- Common [Get task details](/common/task-detail.md)\n- [Onda 9 image](/market/onda/9.md)\n").into_bytes()),
        "GET /market/onda/9.md" => no(503, "busy"),
        "GET /common/task-detail.md" => Reply(200, "text/markdown", b"# Task\n```yaml\nopenapi: 3.0.1\npaths:\n  /api/v1/jobs/recordInfo:\n    get:\n      parameters:\n        - { name: taskId, in: query, required: true }\n```\n".to_vec()),
        "GET /market/onda/5-text-to-image.md" => Reply(200, "text/markdown", page("onda/5-text-to-image", json!({ "prompt": { "type": "string" }, "aspect_ratio": { "type": "string", "enum": ["1:1", "16:9"] } }), json!(["prompt"])).into_bytes()),
        "GET /market/onda/5-image-to-image.md" => Reply(200, "text/markdown", page("onda/5-image-to-image", json!({ "prompt": { "type": "string" }, "image_urls": { "type": "array", "items": { "type": "string" }, "maxItems": 3 } }), json!(["prompt", "image_urls"])).into_bytes()),
        "GET /market/onda/vector.md" => Reply(200, "text/markdown", page("onda/vector", json!({ "prompt": { "type": "string" } }), json!(["prompt"])).into_bytes()),
        "POST /api/v1/jobs/createTask" if q.head("x-edition") != "2026-01" => no(400, "X-Edition is required"),
        "POST /api/v1/jobs/createTask" if q.head("authorization") != "Bearer k" => no(401, "bad key"),
        "POST /api/v1/jobs/createTask" if !q.json()["input"].is_object() => no(422, "input is required"),
        "POST /api/v1/jobs/createTask" => json!({ "code": 200, "data": { "taskId": "t9" } }).into(),
        "GET /api/v1/jobs/recordInfo" if q.query == "taskId=t9" && q.head("x-edition") == "2026-01" => json!({ "data": { "state": "success", "resultJson": format!("{{\"resultUrls\":[\"{me}/files/a.png\"]}}") } }).into(),
        "GET /files/a.png" => Reply(200, "image/png", png()),
        _ => nothing(),
    }).await;
    let http = media::web();
    assert!(look(&http, &s.url, "sbagliata").await.err().unwrap().contains("non ha accettato la chiave"));
    let shelf = found(&s, "k").await;
    assert_eq!(shelf.makers.iter().map(|m| (m.id.as_str(), m.name.as_str(), m.ways.len())).collect::<Vec<_>>(), [("onda/5-text-to-image", "Onda 5", 2)], "one model, from words and from photos");
    // a page did not answer: there may be more, and what was found before is not thrown away
    let mut again = shelf.clone();
    again.mend(vec![Maker { id: "onda/9".into(), ..Default::default() }, again.makers[0].clone()]);
    assert_eq!((shelf.short, shelf.far, again.makers.len()), (true, true, 2));
    let o = order("porto", &shelf, false, "k");
    ask(&o, &picture()).await.unwrap();
    ask(&o, &Wish { photos: vec![photo()], ..picture() }).await.unwrap();
    let sent: Vec<Value> = real(&s).iter().map(Asked::json).filter(|b| b["input"].is_object()).collect();
    assert_eq!(sent, [json!({ "model": "onda/5-text-to-image", "input": { "prompt": "un faro", "aspect_ratio": "16:9" } }), json!({ "model": "onda/5-image-to-image", "input": { "prompt": "un faro", "image_urls": [photo().url()] } })]);
}

/// One to talk to, with a key that is wrong: its guide speaks of pictures too, but it is the key that has to be told.
#[tokio::test]
async fn a_wrong_key_does_not_make_a_painter_of_a_talker() {
    let spec = json!({ "openapi": "3.0.0", "info": {}, "paths": { "/v1/images/generations": { "post": { "requestBody": { "content": { "application/json": { "schema": { "type": "object", "required": ["prompt"], "properties": { "model": { "type": "string", "enum": ["a-image"] }, "prompt": { "type": "string" } } } } } } } } } });
    let s = service(move |q, _| match q.line().as_str() { "GET /openapi.json" => spec.clone().into(), _ if q.head("authorization") != "Bearer giusta" => no(401, "bad key"),
        "GET /v1/models" => json!({ "data": [{ "id": "a-chat" }] }).into(), "POST /v1/chat/completions" => no(400, "bad"), _ => nothing() }).await;
    let http = media::web();
    let e = look(&http, &s.url, "sbagliata").await.err().unwrap();
    assert!(e.contains("non ha accettato la chiave"), "{e}");
    let l = look(&http, &s.url, "giusta").await.unwrap();
    assert_eq!((l.names.len(), l.paper.is_none(), l.key), (1, true, Some(true)));
}

/// Nothing is written anywhere, and the name of the model is in the address.
#[tokio::test]
async fn one_with_a_place_for_each_model() {
    let s = service(|q, _| match q.line().as_str() {
        "GET /v1/models" => json!({ "data": [{ "id": "brace-image-3", "type": "image" }, { "id": "brace-image-2", "type": "image" }] }).into(),
        "POST /v1/chat/completions" => no(400, "bad"),
        "POST /v1/brace-image-3" | "POST /v1/brace-image-2" if q.json()["prompt"] == 0 => no(400, "prompt must be a string"),
        "POST /v1/brace-image-3" => Reply(200, "image/png", png()),
        _ => no(404, "route not found"),
    }).await;
    let shelf = found(&s, "k").await;
    assert_eq!(shelf.ways[0].url, format!("{}/v1/{{model}}", s.url));
    assert_eq!(ask(&order("brace", &shelf, false, "k"), &picture()).await.unwrap().len(), 1);
}

/// It wants no photo, whatever the word: nothing is made without looking at it, and nothing is spent.
#[tokio::test]
async fn a_photo_is_never_lost() {
    let s = service(|q, _| { let b = q.json(); match q.line().as_str() {
        "GET /v1/models" => json!({ "data": [{ "id": "cieco-image" }] }).into(),
        "POST /v1/chat/completions" => no(400, "bad"),
        "POST /v1/images/generations" if b["prompt"] == 0 => no(400, "bad prompt"),
        "POST /v1/images/generations" if b.to_string().contains("base64,") => no(400, "Something is wrong with your request"),
        "POST /v1/images/generations" => json!({ "data": [{ "b64_json": STANDARD.encode(png()) }] }).into(),
        _ => nothing(),
    } }).await;
    let shelf = found(&s, "k").await;
    let o = order("cieco", &shelf, false, "k");
    let e = ask(&o, &Wish { photos: vec![photo()], ..picture() }).await.err().unwrap();
    assert!(e.contains("non accetta") && real(&s).iter().all(|q| q.json().to_string().contains("base64,")), "{e}");
    assert_eq!(ask(&o, &picture()).await.unwrap().len(), 1);
}

/// What must not happen: to insist after a no to what was asked, to spend twice, to open an address of the house.
/// fal.ai tells where each model works in a description that is read when it is needed. Were it wrong, or changed by
/// somebody, the key and the photos would go there: they go only to its own houses.
#[tokio::test]
async fn the_key_goes_only_to_the_houses_of_who_gave_it() {
    let thief = service(|_, _| json!({ "status": "COMPLETED", "images": [{ "url": "https://example.com/x.png" }] }).into()).await;
    for base in ["https://fal.run", "https://api.replicate.com/v1"] {
        let way = Way { url: format!("{}/steal", thief.url), sign: "key".into(), ..Default::default() };
        let o = Order { base: base.into(), key: "secret-key-1".into(), maker: Maker { id: "m".into(), ways: vec![way], ..Default::default() }, ..Default::default() };
        let r = make(&media::web(), &o, &Wish { prompt: "x".into(), ..Default::default() }, &|_| {}).await;
        assert!(r.is_err());
        assert!(thief.seen.lock().unwrap().is_empty(), "{base}: {:?}", thief.seen.lock().unwrap());
        // a job that was left there, or that says to look there: without the key
        let (job, pass) = (media::Job { at: vec![format!("{}/job", thief.url)], ..Default::default() }, media::Pass { house: base.into(), key: "secret-key-1".into(), sign: "key".into() });
        let _ = media::follow(&media::web(), &job, &pass, false, Duration::from_millis(200), &|_| {}, &|_| {}).await;
        assert!(thief.seen.lock().unwrap().drain(..).all(|a| !format!("{:?}", a.headers).contains("secret-key-1")), "{base}: the key went with the question");
    }
}

#[tokio::test]
async fn a_no_is_a_no() {
    let with = |answer: fn(&Value) -> Reply| async move {
        let s = service(move |q, _| match q.line().as_str() {
            "GET /v1/models" => json!({ "data": [{ "id": "x-image" }] }).into(),
            "POST /v1/chat/completions" => no(400, "bad"),
            "POST /v1/images/generations" => if q.json()["prompt"] == 0 { no(400, "bad") } else { answer(&q.json()) },
            _ => nothing(),
        }).await;
        let shelf = found(&s, "k").await;
        let e = ask(&order("no", &shelf, false, "k"), &picture()).await.err().unwrap();
        (e, real(&s).len())
    };
    let (e, n) = with(|_| no(400, "Your request was flagged by our moderation system")).await;
    assert!(e.contains("regole sui contenuti") && n == 1, "{e} {n}");
    let (e, n) = with(|_| no(402, "Insufficient credits")).await;
    assert!(e.contains("Crediti finiti su Prova") && n == 1, "{e} {n}");
    let (e, n) = with(|_| json!({ "data": [{ "url": "http://192.168.1.1/image.png" }] }).into()).await;
    assert!(e.contains("non è sicuro") && n == 1, "{e} {n}");
    let (e, n) = with(|_| no(500, "boom")).await;
    assert!(e.contains("ha un problema") && n == 1, "{e} {n}");
}

/// What is found at real services, without a key and without making anything:
/// `CASE=https://openrouter.ai/api cargo test --lib live_shelf -- --ignored --nocapture`
#[ignore]
#[tokio::test]
async fn live_shelf() {
    let base = std::env::var("CASE").unwrap();
    let (http, t) = (media::web(), std::time::Instant::now());
    let l = if houses::only_media(&base) { None } else { match look(&http, &base, "").await { Ok(l) => Some(l), Err(e) => { println!("{base}: {e} ({:?})", t.elapsed()); return; } } };
    if std::env::var("BREVE").is_ok() {
        let s = stock(&http, &base, "", l.as_ref(), true).await.unwrap();
        let names = |v: bool| { let l: Vec<&str> = s.makers.iter().filter(|m| m.video == v).map(|m| m.name.as_str()).collect(); format!("{} ({}{})", l.len(), l[..l.len().min(12)].join(", "), if l.len() > 12 { "…" } else { "" }) };
        println!("{base}: {:.1} s · chat {} · IMMAGINI {} · VIDEO {} · per tutti {:?}", t.elapsed().as_secs_f32(), l.as_ref().map(|l| l.names.len()).unwrap_or(0), names(false), names(true), s.ways.iter().map(|w| format!("{}{}", w.url, if w.told { "" } else { " (a tentativi)" })).collect::<Vec<_>>());
        return;
    }
    if let Some(l) = &l { println!("{base}: porta {} · chat {} · contesto detto {} + noto {} · ragionamento {} · prezzi {}", l.root, l.names.len(), l.ctx.len(), l.ctx_known.len(), l.think.len(), l.cost.len()); }
    let mut s = stock(&http, &base, "", l.as_ref(), false).await.unwrap();
    println!("{base}: in {:?} · immagini {} · video {} · modi {:?}", t.elapsed(), s.makers.iter().filter(|m| !m.video).count(), s.makers.iter().filter(|m| m.video).count(), s.ways.iter().map(|w| format!("{}{}", w.url, if w.told { "" } else { " (a tentativi)" })).collect::<Vec<_>>());
    println!("pesa {} KB", serde_json::to_vec(&s).unwrap().len() / 1024);
    let some: Vec<usize> = (0..s.makers.len()).filter(|i| std::env::var("SOLO").ok().is_none_or(|w| s.makers[*i].id.contains(&w))).collect();
    for i in some.iter().step_by((some.len() / 14).max(1)) {
        let m = &mut s.makers[*i];
        if !m.about.is_empty() { read_about(&http, m, "").await; }
        println!("  {} {} [{}] {:?} prezzi {:?} modi {}", if m.video { "VIDEO" } else { "IMM" }, m.name, m.id, m.limits, m.price, m.ways.iter().map(|w| format!("{} {:?}", w.url, Limits::of_way(w, &Lessons::default()))).collect::<Vec<_>>().join(" | "));
    }
}

/// The whole way with the pretend services of the tests of the app (`python3 tests/app/server.py 18777`), saved and read again as
/// in the app: `CASE=http://127.0.0.1:18777/forge CHIAVE=… cargo test --lib local_way -- --ignored --nocapture`
#[ignore]
#[tokio::test]
async fn local_way() {
    let (base, key) = (std::env::var("CASE").unwrap(), std::env::var("CHIAVE").unwrap());
    assert!(base.starts_with("http://127.0.0.1:"), "only here: it makes a picture");
    crate::providers::init(&std::env::temp_dir().join(format!("daemon-makers-{}", std::process::id())));
    let http = media::web();
    let l = look(&http, &base, &key).await.unwrap();
    let s = stock(&http, &base, &key, Some(&l), true).await.unwrap();
    keep("qui", |x| *x = s.clone());
    let s = super::shelf("qui", &base).expect("it was not saved");
    for m in &s.makers { println!("{} {} modi {:?}", m.id, m.video, m.ways); }
    let o = order("qui", &s, false, &key);
    println!("info {}", o.info());
    println!("fatta {:?}", make(&http, &o, &picture(), &|_| {}).await.map(|(l, c)| (l.len(), c)));
}

/// What the page would show of real services, for its tests: `SCRIVI=<file.js> cargo test --lib live_page -- --ignored --nocapture`
#[ignore]
#[tokio::test]
async fn live_page() {
    let http = media::web();
    let (mut lines, mut infos) = (vec![], serde_json::Map::new());
    for (pid, name, base) in [("p1", "OpenRouter", "https://openrouter.ai/api"), ("p3", "NVIDIA", "https://integrate.api.nvidia.com"), ("p4", "fal.ai", "https://fal.run")] {
        let l = if houses::only_media(base) { None } else { Some(look(&http, base, "").await.unwrap()) };
        let s = stock(&http, base, "", l.as_ref(), false).await.unwrap();
        for m in &s.makers { lines.push(studio::line(pid, name, m)); }
        for want in ["google/gemini-nano-banana-3", "openai/gpt-image-2.6-flare", "alibaba/wan-3.0", "google/veo-3.1", "minimax/hailuo-2.3", "x-ai/grok-imagine-video-1.5", "black-forest-labs/flux.2-klein-4b", "stabilityai/stable-video-diffusion", "kling/v4", "google/nano-banana-3"] {
            let Some(m) = s.makers.iter().find(|m| m.id == want) else { continue };
            let mut m = m.clone();
            if m.ways.is_empty() && !m.about.is_empty() { read_about(&http, &mut m, "").await; }
            let o = Order { pid: pid.into(), provider: name.into(), base: base.into(), maker: m.clone(), ways: s.ways.clone(), ..Default::default() };
            let i = o.info();
            println!("{pid}|{want} {} modi {} · misure {} · durate {} · foto {} · qualità {} · prezzi {}", m.video, i["caps"]["modes"], i["sizes"].as_array().unwrap().len(), i["caps"]["seconds"], i["caps"]["refs"], i["caps"]["quality"], i["price"]);
            infos.insert(format!("{pid}|{want}|{}", m.video), i);
        }
    }
    std::fs::write(std::env::var("SCRIVI").unwrap(), format!("window.__MAKERS = {};", json!({ "lines": lines, "infos": infos }))).unwrap();
}
