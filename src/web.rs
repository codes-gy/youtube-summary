//! `ytdoc serve`: a one-page local web UI over the same pipeline the CLI runs.

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::{Context, Result};
use axum::Router;
use axum::extract::{DefaultBodyLimit, Multipart, Path as UrlPath, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Json, Response};
use axum::routing::get;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;

use crate::history::{self, History};
use crate::lang::{LANGUAGES, LangCode};
use crate::pipeline::{Event, Options, Outcome, Progress, Stage, run_pipeline};
use crate::source::Source;

const PAGE: &str = include_str!("../templates/web.html");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum JobState {
    Queued,
    Running,
    Done,
    Failed,
    /// The server stopped before the job ended. It is not run again on its own, since that may cost money.
    Interrupted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum StageStatus {
    Pending,
    Running,
    Done,
    Cached,
    Skipped,
    Failed,
}

#[derive(Serialize, Deserialize)]
struct StageRow {
    stage: Stage,
    status: StageStatus,
    detail: Option<String>,
    #[serde(skip)]
    started: Option<Instant>,
    elapsed: Option<f64>,
}

#[derive(Serialize, Deserialize)]
struct Job {
    source: Source,
    translate: Option<LangCode>,
    proofread: bool,
    state: JobState,
    stages: Vec<StageRow>,
    /// Milliseconds since the Unix epoch, which still mean something after a restart.
    created: i64,
    finished: Option<i64>,
    error: Option<String>,
    title: Option<String>,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Finished jobs kept in memory and on disk; older ones are dropped so a long-running server stays small.
const KEEP_FINISHED_JOBS: usize = 100;

struct App {
    defaults: Options,
    port: u16,
    jobs: Mutex<HashMap<u64, Job>>,
    /// Ids in submission order; the single worker takes them one at a time.
    queue: mpsc::UnboundedSender<u64>,
    next_id: AtomicU64,
    history: History,
}

impl App {
    /// Starts from the jobs the last run saved; those it never finished become interrupted.
    fn open(defaults: Options, port: u16, queue: mpsc::UnboundedSender<u64>) -> App {
        let (history, mut jobs) = History::open::<Job>(&defaults.cache_dir);
        let mut interrupted = 0;
        for (id, job) in jobs.iter_mut().filter(|(_, job)| job.finished.is_none()) {
            interrupt(job);
            interrupted += 1;
            let _ = std::fs::remove_dir_all(upload_dir(&defaults.cache_dir, *id));
        }
        prune_finished(&mut jobs, KEEP_FINISHED_JOBS);
        if !jobs.is_empty() {
            crate::log::info("jobs_restored", json!({ "jobs": jobs.len(), "interrupted": interrupted }));
        }
        let next_id = AtomicU64::new(first_free_id(&defaults.cache_dir, &jobs));
        let app = App { defaults, port, jobs: Mutex::new(jobs), queue, next_id, history };
        if interrupted > 0 {
            app.save_jobs();
        }
        app
    }

    /// Writes the job list to disk. Call it without holding the jobs lock.
    fn save_jobs(&self) {
        self.history.save(|| history::to_text(&*self.jobs()));
    }

    fn pdf_path(&self, id: u64) -> PathBuf {
        self.defaults.cache_dir.join("outputs").join(format!("{id}.pdf"))
    }

    fn jobs(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Job>> {
        lock_jobs(&self.jobs)
    }
}

/// A job thread that panics while holding the lock poisons it; the map itself is still
/// consistent (every update is a plain field write), so keep serving it instead of panicking forever.
fn lock_jobs(jobs: &Mutex<HashMap<u64, Job>>) -> std::sync::MutexGuard<'_, HashMap<u64, Job>> {
    jobs.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Where the uploaded file waits; deleted once the pipeline has its own copy in the cache.
fn upload_dir(cache_dir: &Path, id: u64) -> PathBuf {
    cache_dir.join("uploads").join(id.to_string())
}

fn interrupt(job: &mut Job) {
    job.state = JobState::Interrupted;
    job.finished = Some(now_ms());
    job.error = Some("서버가 꺼져서 작업이 중단됐습니다. 같은 영상으로 다시 만들면 끝난 단계는 저장된 결과를 씁니다.".into());
    for row in job.stages.iter_mut().filter(|r| r.status == StageStatus::Running) {
        row.status = StageStatus::Failed;
    }
}

/// One past every id in use. PDFs of forgotten jobs count too, so a new job never overwrites one.
fn first_free_id(cache_dir: &Path, jobs: &HashMap<u64, Job>) -> u64 {
    let on_disk = ["outputs", "uploads"].into_iter().filter_map(|dir| std::fs::read_dir(cache_dir.join(dir)).ok()).flatten();
    let on_disk = on_disk.filter_map(|entry| entry.ok()?.path().file_stem()?.to_str()?.parse().ok());
    jobs.keys().copied().chain(on_disk).max().unwrap_or(0).saturating_add(1)
}

/// Run a job's pipeline, turning a panic into an error so the job ends as failed.
fn run_guarded<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|panic| {
        let msg = panic
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| panic.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "알 수 없는 오류".into());
        Err(anyhow::anyhow!("작업 중 예기치 못한 오류가 났습니다: {msg}"))
    })
}

/// Drop the oldest finished jobs beyond `keep`; queued and running jobs always stay.
fn prune_finished(jobs: &mut HashMap<u64, Job>, keep: usize) {
    let mut finished: Vec<(i64, u64)> = jobs.iter().filter_map(|(&id, job)| job.finished.map(|at| (at, id))).collect();
    if finished.len() <= keep {
        return;
    }
    finished.sort_unstable();
    for (_, id) in &finished[..finished.len() - keep] {
        jobs.remove(id);
    }
}

pub fn serve(port: u16, defaults: Options) -> Result<()> {
    tokio::runtime::Runtime::new()?.block_on(async move {
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let listener = tokio::net::TcpListener::bind(addr)
            .await
            .with_context(|| format!("{addr}에서 열 수 없습니다. 다른 프로그램이 쓰고 있다면 --port로 다른 번호를 고르세요"))?;
        // After the port is ours, so a second start by mistake does not touch the running server's jobs.
        let (tx, rx) = mpsc::unbounded_channel();
        let app = Arc::new(App::open(defaults, port, tx));
        tokio::spawn(worker(app.clone(), rx));
        eprintln!("ytdoc 웹 페이지: http://{addr}  (끝내려면 Ctrl+C)");
        crate::log::info("server_started", json!({ "addr": addr.to_string(), "obsidian": app.defaults.obsidian.is_some() }));
        if let Some(vault) = &app.defaults.obsidian {
            eprintln!("요약을 옵시디언 노트로도 저장합니다: {}", vault.display());
        }
        axum::serve(listener, router(app)).await?;
        Ok(())
    })
}

fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/", get(page))
        .route("/api/jobs", get(list_jobs).post(create_job).layer(DefaultBodyLimit::disable()))
        .route("/api/jobs/{id}", get(job_status))
        .route("/api/jobs/{id}/pdf", get(job_pdf))
        .layer(axum::middleware::from_fn_with_state(app.clone(), local_host_only))
        .layer(axum::middleware::from_fn(log_request))
        .with_state(app)
}

async fn worker(app: Arc<App>, mut rx: mpsc::UnboundedReceiver<u64>) {
    while let Some(id) = rx.recv().await {
        let app = app.clone();
        let _ = tokio::task::spawn_blocking(move || run_job(&app, id)).await;
    }
}

fn run_job(app: &App, id: u64) {
    let (source, opts) = {
        let mut jobs = app.jobs();
        let job = jobs.get_mut(&id).expect("queued job exists");
        job.state = JobState::Running;
        let opts = Options {
            translate: job.translate.clone(),
            proofread: job.proofread,
            output: Some(app.pdf_path(id)),
            ..app.defaults.clone()
        };
        (job.source.clone(), opts)
    };
    crate::log::info("job_started", json!({ "job_id": id }));
    let began = Instant::now();
    let result = run_guarded(|| run_pipeline(&source, &opts, &JobProgress { app, id }));
    let duration_ms = began.elapsed().as_millis() as u64;
    match &result {
        Ok(_) => crate::log::info("job_finished", json!({ "job_id": id, "state": "done", "duration_ms": duration_ms })),
        Err(err) => crate::log::warn(
            "job_finished",
            json!({ "job_id": id, "state": "failed", "duration_ms": duration_ms, "error": format!("{err:#}") }),
        ),
    }
    let _ = std::fs::remove_dir_all(upload_dir(&app.defaults.cache_dir, id));
    finish_job(app, id, result);
    app.save_jobs();
}

fn finish_job(app: &App, id: u64, result: Result<crate::pipeline::Finished>) {
    let mut jobs = app.jobs();
    let job = jobs.get_mut(&id).expect("running job exists");
    job.finished = Some(now_ms());
    match result {
        Ok(done) => {
            job.state = JobState::Done;
            job.title = Some(done.title);
        }
        Err(err) => {
            job.state = JobState::Failed;
            job.error = Some(format!("{err:#}"));
            for row in job.stages.iter_mut().filter(|r| r.status == StageStatus::Running) {
                row.status = StageStatus::Failed;
                row.elapsed = row.started.map(|s| s.elapsed().as_secs_f64());
            }
        }
    }
}

struct JobProgress<'a> {
    app: &'a App,
    id: u64,
}

impl Progress for JobProgress<'_> {
    fn event(&self, event: Event) {
        let mut jobs = self.app.jobs();
        let Some(job) = jobs.get_mut(&self.id) else { return };
        fn row(job: &mut Job, stage: Stage) -> &mut StageRow {
            job.stages.iter_mut().find(|r| r.stage == stage).expect("every stage has a row")
        }
        match event {
            Event::Started(stage) => {
                let r = row(job, stage);
                r.status = StageStatus::Running;
                r.started = Some(Instant::now());
                drop(jobs);
                self.app.save_jobs();
            }
            Event::Detail(stage, msg) => row(job, stage).detail = Some(msg),
            Event::ProofreadEstimate(est) => {
                crate::log::info("proofread_estimate", json!({ "job_id": self.id, "estimate": est }));
                row(job, Stage::Proofread).detail = Some(est.describe());
            }
            Event::Finished(stage, elapsed, outcome) => {
                let r = row(job, stage);
                r.status = match outcome {
                    Outcome::Done => StageStatus::Done,
                    Outcome::Cached => StageStatus::Cached,
                    Outcome::Skipped => StageStatus::Skipped,
                };
                r.detail = None;
                r.elapsed = Some(elapsed.as_secs_f64());
                crate::log::info(
                    "stage_finished",
                    json!({ "job_id": self.id, "stage": stage, "outcome": outcome, "elapsed_ms": elapsed.as_millis() as u64 }),
                );
            }
        }
    }
}

async fn page(State(app): State<Arc<App>>) -> Html<String> {
    let options: String = LANGUAGES
        .iter()
        .map(|l| format!("<option value=\"{}\"{}>{}</option>", l.code, if l.code == "ko" { " selected" } else { "" }, l.native))
        .collect();
    let proofread = if app.defaults.proofread { "checked" } else { "" };
    Html(PAGE.replace("<!--LANGUAGE_OPTIONS-->", &options).replace("{{PROOFREAD_CHECKED}}", proofread))
}

fn bad_request(msg: impl Into<String>) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({ "error": msg.into() }))).into_response()
}

/// Another website open in the same browser must not be able to start jobs.
fn same_origin(headers: &HeaderMap, port: u16) -> bool {
    match headers.get(header::ORIGIN).and_then(|o| o.to_str().ok()) {
        None => true,
        Some(origin) => [format!("http://127.0.0.1:{port}"), format!("http://localhost:{port}")].contains(&origin.to_string()),
    }
}

/// A website whose domain re-resolves to 127.0.0.1 (DNS rebinding) reaches this server
/// with its own name in `Host`; only our own names may read jobs and PDFs.
fn local_host(headers: &HeaderMap, port: u16) -> bool {
    headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .is_some_and(|host| [format!("127.0.0.1:{port}"), format!("localhost:{port}")].iter().any(|ok| ok == host))
}

async fn local_host_only(
    State(app): State<Arc<App>>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if !local_host(request.headers(), app.port) {
        return (StatusCode::FORBIDDEN, "ytdoc은 http://127.0.0.1 주소로만 엽니다.").into_response();
    }
    next.run(request).await
}

/// The status page polls `/api/jobs/{id}` about once a second; logging every successful poll
/// would bury the other lines, so only failed polls are logged.
fn should_log_request(method: &axum::http::Method, path: &str, status: StatusCode) -> bool {
    let poll = method == axum::http::Method::GET && path.starts_with("/api/jobs/") && !path.ends_with("/pdf");
    !(poll && status.is_success())
}

/// One `http_request` line per request: method, path (no query), status and time taken.
async fn log_request(request: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_string();
    let began = Instant::now();
    let response = next.run(request).await;
    let status = response.status();
    if should_log_request(&method, &path, status) {
        let fields = json!({
            "method": method.as_str(),
            "path": path,
            "status": status.as_u16(),
            "duration_ms": began.elapsed().as_millis() as u64,
        });
        if status.is_server_error() || status.is_client_error() {
            crate::log::warn("http_request", fields);
        } else {
            crate::log::info("http_request", fields);
        }
    }
    response
}

async fn create_job(State(app): State<Arc<App>>, headers: HeaderMap, form: Multipart) -> Response {
    if !same_origin(&headers, app.port) {
        return (StatusCode::FORBIDDEN, Json(json!({ "error": "다른 사이트에서 온 요청은 받지 않습니다." }))).into_response();
    }
    let id = app.next_id.fetch_add(1, Ordering::Relaxed);
    let upload_dir = upload_dir(&app.defaults.cache_dir, id);
    let Form { source, translate, proofread } = match read_form(form, &upload_dir, app.defaults.proofread).await {
        Ok(form) => form,
        Err(msg) => {
            // Whatever was wrong, no job will come to delete the file.
            let _ = tokio::fs::remove_dir_all(&upload_dir).await;
            return bad_request(msg);
        }
    };
    let stages = Stage::ALL
        .iter()
        .map(|&stage| StageRow { stage, status: StageStatus::Pending, detail: None, started: None, elapsed: None })
        .collect();
    // No URL or file name in the log: only what kind of source it was.
    let source_kind = match &source {
        Source::YouTube { .. } => "youtube",
        Source::LocalFile { .. } => "file",
    };
    let translate_code = translate.as_ref().map(|l| l.to_string());
    app.jobs().insert(
        id,
        Job {
            source,
            translate,
            proofread,
            state: JobState::Queued,
            stages,
            created: now_ms(),
            finished: None,
            error: None,
            title: None,
        },
    );
    prune_finished(&mut app.jobs(), KEEP_FINISHED_JOBS);
    let saver = app.clone();
    let _ = tokio::task::spawn_blocking(move || saver.save_jobs()).await;
    crate::log::info("job_queued", json!({ "job_id": id, "source": source_kind, "translate": translate_code, "proofread": proofread }));
    let _ = app.queue.send(id);
    Json(json!({ "id": id })).into_response()
}

struct Form {
    source: Source,
    translate: Option<LangCode>,
    proofread: bool,
}

/// Reads the submitted form, saving an uploaded file into `upload_dir`. The error is for the user.
async fn read_form(mut form: Multipart, upload_dir: &Path, default_proofread: bool) -> Result<Form, String> {
    let (mut url, mut upload, mut translate) = (None::<String>, None::<PathBuf>, None::<LangCode>);
    let mut proofread = default_proofread;
    while let Some(field) = form.next_field().await.map_err(|e| format!("업로드가 중간에 끊겼습니다: {e}"))? {
        match field.name().unwrap_or_default() {
            "url" => url = field.text().await.ok().filter(|u| !u.trim().is_empty()),
            "translate" => {
                let code = field.text().await.unwrap_or_default();
                if !code.is_empty() {
                    translate = Some(code.parse()?);
                }
            }
            "proofread" => {
                let value = field.text().await.unwrap_or_default();
                proofread = value.parse().map_err(|_| "proofread에는 true나 false만 쓸 수 있습니다.")?;
            }
            "file" => upload = Some(save_upload(field, upload_dir).await.map_err(|e| format!("파일을 받지 못했습니다: {e:#}"))?),
            _ => {}
        }
    }
    let source = match (upload, url) {
        (Some(path), _) => Source::LocalFile { path },
        (None, Some(url)) => Source::parse_youtube(&url).ok_or("YouTube 영상 주소가 아닙니다. 예: https://www.youtube.com/watch?v=...")?,
        (None, None) => return Err("YouTube 주소를 넣거나 영상 파일을 골라 주세요.".into()),
    };
    Ok(Form { source, translate, proofread })
}

/// Stream one multipart file field to disk without holding it in memory.
async fn save_upload(mut field: axum::extract::multipart::Field<'_>, dir: &Path) -> Result<PathBuf> {
    let name = field
        .file_name()
        .and_then(|n| Path::new(n).file_name())
        .map(|n| n.to_string_lossy().replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "_"))
        .filter(|n| !n.is_empty() && !n.starts_with('.'))
        .unwrap_or_else(|| "upload.mp4".into());
    tokio::fs::create_dir_all(dir).await?;
    let path = dir.join(name);
    let mut file = tokio::fs::File::create(&path).await?;
    let mut size = 0u64;
    while let Some(chunk) = field.chunk().await? {
        size += chunk.len() as u64;
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    anyhow::ensure!(size > 0, "빈 파일입니다");
    Ok(std::path::absolute(&path)?)
}

/// Every job, newest first, without its stages.
async fn list_jobs(State(app): State<Arc<App>>) -> Json<Vec<Value>> {
    let jobs = app.jobs();
    let mut ids: Vec<u64> = jobs.keys().copied().collect();
    ids.sort_unstable_by(|a, b| b.cmp(a));
    Json(ids.iter().map(|id| job_summary(*id, &jobs[id])).collect())
}

async fn job_status(State(app): State<Arc<App>>, UrlPath(id): UrlPath<u64>) -> Response {
    let jobs = app.jobs();
    let Some(job) = jobs.get(&id) else {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "그런 작업이 없습니다. 오래된 작업은 목록에서 지워집니다." }))).into_response();
    };
    let ahead = jobs
        .iter()
        .filter(|(other, j)| **other < id && matches!(j.state, JobState::Queued | JobState::Running))
        .count();
    Json(job_view(id, job, ahead)).into_response()
}

fn job_summary(id: u64, job: &Job) -> Value {
    let label = match &job.source {
        Source::YouTube { id } => Source::youtube_url(id),
        Source::LocalFile { path } => path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
    };
    let translate = job.translate.as_ref().and_then(|l| LANGUAGES.iter().find(|x| x.code == l.as_str())).map(|l| l.native);
    json!({
        "id": id,
        "label": label,
        "translate": translate,
        "proofread": job.proofread,
        "state": job.state,
        "created": job.created,
        "title": job.title,
    })
}

fn job_view(id: u64, job: &Job, ahead: usize) -> Value {
    let stages: Vec<Value> = job
        .stages
        .iter()
        .map(|r| {
            let elapsed = r.elapsed.or_else(|| match r.status {
                StageStatus::Running => r.started.map(|s| s.elapsed().as_secs_f64()),
                _ => None,
            });
            json!({ "key": r.stage, "label": r.stage.label(), "status": r.status, "detail": r.detail, "elapsed": elapsed })
        })
        .collect();
    let elapsed_ms = job.finished.unwrap_or_else(now_ms).saturating_sub(job.created).max(0);
    let mut view = job_summary(id, job);
    view["ahead"] = json!(ahead);
    view["stages"] = json!(stages);
    view["elapsed"] = json!(elapsed_ms as f64 / 1000.0);
    view["error"] = json!(job.error);
    view
}

async fn job_pdf(State(app): State<Arc<App>>, UrlPath(id): UrlPath<u64>) -> Response {
    let (pdf, title) = {
        let jobs = app.jobs();
        match jobs.get(&id) {
            Some(Job { state: JobState::Done, title, .. }) => (app.pdf_path(id), title.clone().unwrap_or_default()),
            _ => return (StatusCode::NOT_FOUND, "PDF가 아직 없습니다.").into_response(),
        }
    };
    let bytes = match tokio::fs::read(&pdf).await {
        Ok(bytes) => bytes,
        Err(_) => return (StatusCode::NOT_FOUND, "PDF 파일이 지워졌습니다.").into_response(),
    };
    let disposition = format!("attachment; filename=\"ytdoc.pdf\"; filename*=UTF-8''{}", percent_encode(&pdf_file_name(&title)));
    let mut response = bytes.into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/pdf"));
    if let Ok(value) = HeaderValue::from_str(&disposition) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    response
}

fn pdf_file_name(title: &str) -> String {
    let clean: String = title
        .chars()
        .map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { ' ' } else { c })
        .collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean: String = clean.chars().take(80).collect();
    if clean.is_empty() { "ytdoc.pdf".into() } else { format!("{clean}.pdf") }
}

fn percent_encode(text: &str) -> String {
    text.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_name_is_safe_and_readable() {
        assert_eq!(pdf_file_name("HTML: caniuse / 호환성?"), "HTML caniuse 호환성.pdf");
        assert_eq!(pdf_file_name("  "), "ytdoc.pdf");
        assert_eq!(percent_encode("가 a.pdf"), "%EA%B0%80%20a.pdf");
    }

    #[test]
    fn only_local_origins_may_post() {
        let mut headers = HeaderMap::new();
        assert!(same_origin(&headers, 8000));
        headers.insert(header::ORIGIN, HeaderValue::from_static("http://127.0.0.1:8000"));
        assert!(same_origin(&headers, 8000));
        headers.insert(header::ORIGIN, HeaderValue::from_static("https://evil.example"));
        assert!(!same_origin(&headers, 8000));
    }

    #[test]
    fn only_local_host_names_are_served() {
        let mut headers = HeaderMap::new();
        assert!(!local_host(&headers, 8000));
        for (host, ok) in [("127.0.0.1:8000", true), ("localhost:8000", true), ("evil.example:8000", false), ("127.0.0.1:9000", false)] {
            headers.insert(header::HOST, HeaderValue::from_static(host));
            assert_eq!(local_host(&headers, 8000), ok, "{host}");
        }
    }

    fn job(state: JobState, finished: Option<i64>) -> Job {
        Job {
            source: Source::YouTube { id: "abc".into() },
            translate: None,
            proofread: true,
            state,
            stages: vec![],
            created: now_ms(),
            finished,
            error: None,
            title: None,
        }
    }

    #[test]
    fn a_panicking_job_becomes_an_error() {
        let result: Result<()> = run_guarded(|| panic!("boom"));
        let err = format!("{:#}", result.unwrap_err());
        assert!(err.contains("boom"), "{err}");
    }

    #[test]
    fn jobs_stay_readable_after_a_panic_poisons_the_lock() {
        let jobs = Arc::new(Mutex::new(HashMap::new()));
        let poisoner = jobs.clone();
        let _ = std::thread::spawn(move || {
            let _guard = poisoner.lock().unwrap();
            panic!("panic while holding the jobs lock");
        })
        .join();
        assert!(jobs.is_poisoned());
        lock_jobs(&jobs).insert(1, job(JobState::Queued, None));
        assert_eq!(lock_jobs(&jobs).len(), 1);
    }

    #[test]
    fn successful_status_polls_are_not_logged() {
        use axum::http::Method;
        assert!(!should_log_request(&Method::GET, "/api/jobs/3", StatusCode::OK));
        assert!(should_log_request(&Method::GET, "/api/jobs/3", StatusCode::NOT_FOUND));
        assert!(should_log_request(&Method::GET, "/api/jobs/3/pdf", StatusCode::OK));
        assert!(should_log_request(&Method::POST, "/api/jobs", StatusCode::OK));
        assert!(should_log_request(&Method::GET, "/", StatusCode::OK));
        assert!(should_log_request(&Method::GET, "/", StatusCode::FORBIDDEN));
    }

    #[test]
    fn only_the_newest_finished_jobs_are_kept() {
        let start = now_ms();
        let mut jobs = HashMap::new();
        for id in 1..=5 {
            jobs.insert(id, job(JobState::Done, Some(start + id as i64)));
        }
        jobs.insert(6, job(JobState::Running, None));
        jobs.insert(7, job(JobState::Queued, None));
        jobs.insert(8, job(JobState::Failed, Some(start)));
        prune_finished(&mut jobs, 2);
        let mut left: Vec<u64> = jobs.keys().copied().collect();
        left.sort_unstable();
        assert_eq!(left, vec![4, 5, 6, 7]);
    }

    fn defaults(cache: &Path) -> Options {
        Options {
            cache_dir: cache.into(),
            whisper_model: "tiny".into(),
            max_images: 2,
            summarizer: crate::claude::BackendChoice::Auto,
            proofread: true,
            translate: None,
            output: None,
            obsidian: None,
        }
    }

    /// A real server on a free port, without the worker, so jobs stay queued.
    struct TestServer {
        app: Arc<App>,
        url: String,
        _queue: mpsc::UnboundedReceiver<u64>,
    }

    impl TestServer {
        async fn start(defaults: Options) -> TestServer {
            let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let (tx, rx) = mpsc::unbounded_channel();
            let app = Arc::new(App::open(defaults, port, tx));
            let router = router(app.clone());
            tokio::spawn(async move { axum::serve(listener, router).await });
            TestServer { app, url: format!("http://127.0.0.1:{port}"), _queue: rx }
        }

        async fn get(&self, path: &str) -> reqwest::Response {
            reqwest::get(format!("{}{path}", self.url)).await.unwrap()
        }

        /// Submits the form with these text fields.
        async fn submit(&self, fields: &[(&str, &str)]) -> reqwest::Response {
            let parts: String =
                fields.iter().map(|(k, v)| format!("--b\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n")).collect();
            reqwest::Client::new()
                .post(format!("{}/api/jobs", self.url))
                .header("content-type", "multipart/form-data; boundary=b")
                .body(format!("{parts}--b--\r\n"))
                .send()
                .await
                .unwrap()
        }

        /// Submits a video with these extra fields and returns the job's id.
        async fn submit_video(&self, extra: &[(&str, &str)]) -> u64 {
            let mut fields = vec![("url", "https://youtu.be/JdgjWfve1DY")];
            fields.extend(extra);
            let res = self.submit(&fields).await;
            assert_eq!(res.status(), 200);
            res.json::<Value>().await.unwrap()["id"].as_u64().unwrap()
        }
    }

    #[tokio::test]
    async fn the_form_chooses_proofreading_and_the_server_option_is_the_default() {
        let dir = tempfile::tempdir().unwrap();
        for default in [true, false] {
            let server = TestServer::start(Options { proofread: default, ..defaults(dir.path()) }).await;
            let page = server.get("/").await.text().await.unwrap();
            let switch = page.lines().find(|l| l.contains(r#"id="proofread""#)).expect("the page has the switch");
            assert_eq!(switch.contains(" checked"), default, "{switch}");
            for (fields, expected) in [(&[][..], default), (&[("proofread", "true")][..], true), (&[("proofread", "false")][..], false)] {
                let id = server.submit_video(fields).await;
                assert_eq!(server.app.jobs()[&id].proofread, expected, "{fields:?}");
                let job: Value = server.get(&format!("/api/jobs/{id}")).await.json().await.unwrap();
                assert_eq!(job["proofread"], expected);
            }
        }
    }

    #[tokio::test]
    async fn an_unknown_proofread_value_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let server = TestServer::start(defaults(dir.path())).await;
        let res = server.submit(&[("url", "https://youtu.be/JdgjWfve1DY"), ("proofread", "maybe")]).await;
        assert_eq!(res.status(), 400);
        assert!(server.app.jobs().is_empty());
    }

    #[tokio::test]
    async fn a_refused_form_leaves_no_uploaded_file() {
        let dir = tempfile::tempdir().unwrap();
        let server = TestServer::start(defaults(dir.path())).await;
        for bad in ["proofread", "translate"] {
            let res = server.submit(&[("file\"; filename=\"a.mp4", "video"), (bad, "not valid")]).await;
            assert_eq!(res.status(), 400);
            let left = std::fs::read_dir(dir.path().join("uploads")).unwrap().count();
            assert_eq!(left, 0, "after a bad {bad} value");
        }
    }

    /// What a restart does: the old server is gone and a new one opens the same folder.
    fn open(cache: &Path) -> App {
        App::open(defaults(cache), 8000, mpsc::unbounded_channel().0)
    }

    #[tokio::test]
    async fn finished_jobs_and_their_pdf_are_there_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let app = open(dir.path());
        app.jobs().insert(1, job(JobState::Running, None));
        app.jobs().insert(2, job(JobState::Running, None));
        std::fs::create_dir_all(dir.path().join("outputs")).unwrap();
        std::fs::write(app.pdf_path(1), "%PDF-1").unwrap();
        finish_job(&app, 1, Ok(crate::pipeline::Finished { pdf: app.pdf_path(1), title: "제목".into(), note: None }));
        finish_job(&app, 2, Err(anyhow::anyhow!("받지 못함")));
        app.save_jobs();
        drop(app);

        let server = TestServer::start(defaults(dir.path())).await;
        let list: Value = server.get("/api/jobs").await.json().await.unwrap();
        let states: Vec<(u64, &str)> =
            list.as_array().unwrap().iter().map(|j| (j["id"].as_u64().unwrap(), j["state"].as_str().unwrap())).collect();
        assert_eq!(states, [(2, "failed"), (1, "done")], "newest first");
        assert_eq!(list[1]["title"], "제목");
        let failed: Value = server.get("/api/jobs/2").await.json().await.unwrap();
        assert_eq!(failed["error"], "받지 못함");
        assert_eq!(server.get("/api/jobs/1/pdf").await.text().await.unwrap(), "%PDF-1");
        assert_eq!(server.get("/api/jobs/2/pdf").await.status(), 404);
    }

    #[tokio::test]
    async fn jobs_cut_off_by_a_stop_are_interrupted_and_not_run_again() {
        let dir = tempfile::tempdir().unwrap();
        let app = open(dir.path());
        let mut running = job(JobState::Running, None);
        running.stages = vec![
            StageRow { stage: Stage::Download, status: StageStatus::Done, detail: None, started: None, elapsed: Some(1.0) },
            StageRow { stage: Stage::Transcribe, status: StageStatus::Pending, detail: None, started: None, elapsed: None },
        ];
        app.jobs().insert(1, running);
        app.jobs().insert(2, job(JobState::Queued, None));
        // The stage event alone must reach the disk: a killed server gets no other chance to save.
        JobProgress { app: &app, id: 1 }.event(Event::Started(Stage::Transcribe));
        let upload = upload_dir(dir.path(), 2);
        std::fs::create_dir_all(&upload).unwrap();
        drop(app);

        let (tx, mut queue) = mpsc::unbounded_channel();
        let app = App::open(defaults(dir.path()), 8000, tx);
        assert!(queue.try_recv().is_err(), "nothing is queued again");
        assert!(!upload.exists(), "the upload is not needed any more");
        let jobs = app.jobs();
        for id in [1, 2] {
            assert_eq!(jobs[&id].state, JobState::Interrupted);
            assert!(jobs[&id].finished.is_some(), "it counts toward the limit on finished jobs");
            assert!(jobs[&id].error.as_ref().unwrap().contains("중단"));
        }
        let stages: Vec<StageStatus> = jobs[&1].stages.iter().map(|r| r.status).collect();
        assert_eq!(stages, [StageStatus::Done, StageStatus::Failed]);
    }

    #[tokio::test]
    async fn a_submitted_job_is_on_disk_before_the_reply() {
        let dir = tempfile::tempdir().unwrap();
        let server = TestServer::start(defaults(dir.path())).await;
        let id = server.submit_video(&[]).await;
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(dir.path().join("web-jobs.json")).unwrap()).unwrap();
        assert_eq!(saved["jobs"][id.to_string()]["state"], "queued");
    }

    #[tokio::test]
    async fn the_server_works_with_a_broken_job_file_and_failing_writes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("web-jobs.json"), "{ half").unwrap();
        std::fs::create_dir(dir.path().join("web-jobs.tmp")).unwrap();
        let server = TestServer::start(defaults(dir.path())).await;
        let id = server.submit_video(&[]).await;
        assert_eq!(server.get(&format!("/api/jobs/{id}")).await.status(), 200);
        assert!(!dir.path().join("web-jobs.json").exists(), "the broken file was set aside and no write succeeded");
    }

    #[test]
    fn a_restart_keeps_the_limit_on_finished_jobs() {
        let dir = tempfile::tempdir().unwrap();
        let app = open(dir.path());
        for id in 1..=KEEP_FINISHED_JOBS as u64 + 5 {
            app.jobs().insert(id, job(JobState::Done, Some(id as i64)));
        }
        app.save_jobs();
        drop(app);
        let app = open(dir.path());
        assert_eq!(app.jobs().len(), KEEP_FINISHED_JOBS);
        assert!(!app.jobs().contains_key(&5) && app.jobs().contains_key(&6), "the oldest go first");
    }

    #[test]
    fn new_ids_never_reuse_a_pdf_left_by_a_forgotten_job() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(first_free_id(dir.path(), &HashMap::new()), 1);
        std::fs::create_dir_all(dir.path().join("outputs")).unwrap();
        std::fs::write(dir.path().join("outputs/7.pdf"), "").unwrap();
        assert_eq!(first_free_id(dir.path(), &HashMap::new()), 8);
        assert_eq!(first_free_id(dir.path(), &HashMap::from([(9, job(JobState::Done, Some(0)))])), 10);
    }
}
