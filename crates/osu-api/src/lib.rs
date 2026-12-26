use std::thread;
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use thiserror::Error;

const TOKEN_URL: &str = "https://osu.ppy.sh/oauth/token";
const API_URL: &str = "https://osu.ppy.sh/api/v2";
const FILE_URL: &str = "https://osu.ppy.sh/osu";
const BATCH: usize = 50;
const HOUR: u64 = 3600;
pub const MAX_SUBMISSION: usize = 4 * 1024 * 1024;
pub const MAX_REPLAY: usize = 4 * 1024 * 1024;
pub const MAX_PICTURE: usize = 4 * 1024 * 1024;
const UPLOAD_BASE: Duration = Duration::from_secs(30);
const SLOWEST_UPLOAD_BYTES_PER_SECOND: usize = 32 * 1024;
pub const SERVER_URL: &str = "https://osu.scans.moe";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Credentials {
    pub client_id: String,
    pub client_secret: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub retry_after: Option<u64>,
    pub body: Vec<u8>,
}

pub trait Transport {
    fn post_form(&mut self, url: &str, form: &[(&str, &str)]) -> Result<Response, ApiError>;
    fn get(&mut self, url: &str, token: &str) -> Result<Response, ApiError>;
    fn post_json(&mut self, url: &str, body: &[u8], token: &str) -> Result<Response, ApiError>;
    fn delete(&mut self, url: &str, token: &str) -> Result<Response, ApiError>;
    fn put(&mut self, url: &str, body: &[u8], token: &str) -> Result<Response, ApiError>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserKey {
    Username,
    Id,
}

impl UserKey {
    fn as_str(self) -> &'static str {
        match self {
            UserKey::Username => "username",
            UserKey::Id => "id",
        }
    }
}

#[derive(Debug, Error)]
pub enum ApiError {
    #[error("cannot reach the osu! API: {0}")]
    Network(String),
    #[error("the osu! API answered {status} for {url}")]
    Status { status: u16, url: String },
    #[error("unexpected answer from the osu! API for {url}")]
    Format {
        url: String,
        source: serde_json::Error,
    },
    #[error("cannot reach the osu!Scans server: {0}")]
    Server(String),
    #[error("the osu!Scans server is busy; try again in {retry_after} s")]
    Busy { retry_after: u64 },
    #[error("the osu!Scans server is busy today; add your own API keys to scan now")]
    BusyToday,
    #[error("your osu! login has expired; log in again")]
    LoginRequired,
    #[error("the scan was cancelled")]
    Cancelled,
    #[error(
        "you can send five new scans an hour; try again in {} min",
        .retry_after.div_ceil(60)
    )]
    TooSoon { retry_after: u64 },
    #[error("this scan belongs to another player")]
    NotYourScan,
    #[error("this scan has no Potential Top to publish")]
    NoPotentialTop,
    #[error("this scan is no longer on the osu!Scans server")]
    NotOnServer,
    #[error("the osu!Scans server has no such play in this scan")]
    NoSuchPlay,
    #[error(
        "this scan is too big to send ({:.1} MB; the server takes 4 MB)",
        megabytes(.bytes)
    )]
    TooBig { bytes: usize },
    #[error("the osu!Scans server refused this scan")]
    BadScan,
    #[error("the osu!Scans server says this file is not a whole osu!standard replay")]
    NotAReplay,
    #[error("this replay is not the lost play it was chosen for")]
    ReplayMismatch,
    #[error("this replay was played under a name that is not yours")]
    NotYourReplay,
    #[error("this replay is already attached to another play of the scan")]
    ReplayUsed,
    #[error(
        "your replays on the osu!Scans server have reached their limit (100 MB, 1000 new a month); they will go out later"
    )]
    ReplayQuota,
    #[error("the osu!Scans server takes no new replays right now; they will go out later")]
    ReplaysPaused { retry_after: u64 },
    #[error(
        "this replay is too big to share ({:.1} MB; the server takes 4 MB)",
        megabytes(.bytes)
    )]
    ReplayTooBig { bytes: usize },
    #[error("the osu!Scans server takes no new pictures right now; try again later")]
    PicturesPaused { retry_after: u64 },
    #[error("the osu!Scans server takes no more pictures from you this month")]
    PictureQuota,
    #[error("the osu!Scans server takes no pictures from your account")]
    PicturesBlocked,
    #[error("make a scan while you are logged in first")]
    NoScan,
    #[error(
        "this picture is too big to share ({:.1} MB; the server takes 4 MB): set fewer Plays on pictures",
        megabytes(.bytes)
    )]
    PictureTooBig { bytes: usize },
    #[error("the osu!Scans server answered {status} for {url}")]
    ServerStatus { status: u16, url: String },
    #[error("unexpected answer from the osu!Scans server for {url}")]
    ServerFormat {
        url: String,
        source: serde_json::Error,
    },
}

fn megabytes(bytes: &usize) -> f64 {
    *bytes as f64 / 1_048_576.0
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Beatmapset {
    pub status: String,
    pub ranked_date: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
}

impl Beatmapset {
    pub fn name(&self) -> Option<String> {
        Some(format!(
            "{} - {}",
            self.artist.as_ref()?,
            self.title.as_ref()?
        ))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Beatmap {
    pub id: u32,
    #[serde(default)]
    pub beatmapset_id: Option<u32>,
    pub checksum: Option<String>,
    pub status: String,
    pub beatmapset: Option<Beatmapset>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct User {
    pub id: u32,
    pub username: String,
    #[serde(default)]
    pub previous_usernames: Vec<String>,
    #[serde(default)]
    pub statistics: Option<UserStatistics>,
    #[serde(default)]
    pub monthly_playcounts: Vec<MonthlyPlaycount>,
    #[serde(default)]
    pub beatmap_playcounts_count: Option<u32>,
    #[serde(default)]
    pub rank_highest: Option<RankHighest>,
    #[serde(default)]
    pub rank_history: Option<RankHistory>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct RankHighest {
    pub rank: u32,
    pub updated_at: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct RankHistory {
    #[serde(default)]
    pub data: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct MonthlyPlaycount {
    pub start_date: String,
    pub count: u32,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct UserStatistics {
    pub pp: f64,
    pub hit_accuracy: f64,
    pub global_rank: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ScoreStatistics {
    pub count_300: u32,
    pub count_100: u32,
    pub count_50: u32,
    pub count_miss: u32,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ScoreBeatmap {
    pub id: u32,
    pub version: String,
    pub checksum: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ScoreBeatmapset {
    pub id: u32,
    pub artist: String,
    pub title: String,
    pub creator: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Score {
    pub id: u64,
    #[serde(default)]
    pub best_id: Option<u64>,
    #[serde(default, rename = "type")]
    pub kind: String,
    pub pp: Option<f64>,
    pub accuracy: f64,
    pub mods: Vec<String>,
    pub score: u64,
    #[serde(default)]
    pub max_combo: u32,
    pub rank: String,
    pub created_at: String,
    pub statistics: ScoreStatistics,
    pub beatmap: ScoreBeatmap,
    pub beatmapset: ScoreBeatmapset,
}

impl Score {
    pub fn page(&self) -> Option<String> {
        match self.best_id {
            Some(id) => (id > 0).then(|| format!("osu/{id}")),
            None => self.is_lazer().then(|| self.id.to_string()),
        }
    }

    pub fn is_lazer(&self) -> bool {
        self.kind == "solo_score"
    }
}

pub const BEST_PAGE: u32 = 100;

pub struct Client<T> {
    transport: T,
    credentials: Credentials,
    token: Option<String>,
    pause: Duration,
    last_request: Option<Instant>,
}

impl<T: Transport> Client<T> {
    pub fn new(transport: T, credentials: Credentials) -> Self {
        Self {
            transport,
            credentials,
            token: None,
            pause: Duration::from_secs(1),
            last_request: None,
        }
    }

    pub fn with_pause(mut self, pause: Duration) -> Self {
        self.pause = pause;
        self
    }

    pub fn check(&mut self) -> Result<(), ApiError> {
        self.renew_token()
    }

    pub fn beatmaps(&mut self, ids: &[u32]) -> Result<Vec<Beatmap>, ApiError> {
        let mut found = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(BATCH) {
            let query: Vec<String> = chunk.iter().map(|id| format!("ids[]={id}")).collect();
            let url = format!("{API_URL}/beatmaps?{}", query.join("&"));
            if let Some(page) = self.get_json::<Beatmaps>(&url)? {
                found.extend(page.beatmaps);
            }
        }
        Ok(found)
    }

    pub fn lookup(&mut self, checksum: &str) -> Result<Option<Beatmap>, ApiError> {
        self.get_json(&format!(
            "{API_URL}/beatmaps/lookup?checksum={}",
            encode(checksum)
        ))
    }

    pub fn user(&mut self, name: &str) -> Result<User, ApiError> {
        self.user_by(UserKey::Username, name)
    }

    pub fn user_by(&mut self, key: UserKey, value: &str) -> Result<User, ApiError> {
        let url = format!("{API_URL}/users/{}/osu?key={}", encode(value), key.as_str());
        self.get_json(&url)?
            .ok_or(ApiError::Status { status: 404, url })
    }

    pub fn best_scores(&mut self, user_id: u32, offset: u32) -> Result<Vec<Score>, ApiError> {
        let url = format!(
            "{API_URL}/users/{user_id}/scores/best?mode=osu&limit={BEST_PAGE}&offset={offset}"
        );
        Ok(self.get_json(&url)?.unwrap_or_default())
    }

    pub fn top_plays(&mut self, user_id: u32) -> Result<Vec<Score>, ApiError> {
        top_pages(|offset| self.best_scores(user_id, offset))
    }

    fn renew_token(&mut self) -> Result<(), ApiError> {
        self.wait();
        let form = [
            ("client_id", self.credentials.client_id.as_str()),
            ("client_secret", self.credentials.client_secret.as_str()),
            ("grant_type", "client_credentials"),
            ("scope", "public"),
        ];
        let response = self.transport.post_form(TOKEN_URL, &form)?;
        if response.status != 200 {
            return Err(ApiError::Status {
                status: response.status,
                url: TOKEN_URL.into(),
            });
        }
        let token: Token = parse(TOKEN_URL, &response.body)?;
        self.token = Some(token.access_token);
        Ok(())
    }

    pub fn osu_file(&mut self, beatmap_id: u32) -> Result<Vec<u8>, ApiError> {
        Ok(self
            .get_bytes(&format!("{FILE_URL}/{beatmap_id}"))?
            .unwrap_or_default())
    }

    fn get_json<D: DeserializeOwned>(&mut self, url: &str) -> Result<Option<D>, ApiError> {
        match self.get_bytes(url)? {
            Some(body) => parse(url, &body).map(Some),
            None => Ok(None),
        }
    }

    fn get_bytes(&mut self, url: &str) -> Result<Option<Vec<u8>>, ApiError> {
        let mut renewed = false;
        let mut throttled = 0;
        loop {
            let token = match &self.token {
                Some(token) => token.clone(),
                None => {
                    self.renew_token()?;
                    self.token.clone().unwrap_or_default()
                }
            };
            self.wait();
            let response = self.transport.get(url, &token)?;
            match response.status {
                200 => return Ok(Some(response.body)),
                404 => return Ok(None),
                401 if !renewed => {
                    renewed = true;
                    self.token = None;
                }
                429 if throttled < 3 => {
                    throttled += 1;
                    thread::sleep(Duration::from_secs(response.retry_after.unwrap_or(60)));
                }
                status => {
                    return Err(ApiError::Status {
                        status,
                        url: url.into(),
                    });
                }
            }
        }
    }

    fn wait(&mut self) {
        if let Some(last) = self.last_request {
            let elapsed = last.elapsed();
            if elapsed < self.pause {
                thread::sleep(self.pause - elapsed);
            }
        }
        self.last_request = Some(Instant::now());
    }
}

fn top_pages(
    mut page: impl FnMut(u32) -> Result<Vec<Score>, ApiError>,
) -> Result<Vec<Score>, ApiError> {
    let mut plays = Vec::new();
    for offset in [0, BEST_PAGE] {
        let scores = page(offset)?;
        let short = scores.len() < BEST_PAGE as usize;
        plays.extend(scores);
        if short {
            break;
        }
    }
    Ok(plays)
}

#[derive(Debug, Default, Deserialize)]
pub struct MapsAnswer {
    pub beatmaps: Vec<Beatmap>,
    #[serde(default)]
    pub missing_ids: Vec<u32>,
    #[serde(default)]
    pub missing_md5s: Vec<String>,
    #[serde(default)]
    pub pending_ids: Vec<u32>,
    #[serde(default)]
    pub pending_md5s: Vec<String>,
    #[serde(default)]
    pub retry_after: Option<u64>,
}

#[derive(Serialize)]
struct MapsQuestion<'a> {
    ids: &'a [u32],
    md5s: &'a [String],
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    names: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Login {
    pub token: String,
    pub osu_id: u32,
    pub username: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Submission {
    pub id: String,
    pub visibility: String,
    pub status: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Picture {
    pub url: String,
    pub page: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct SubmissionInfo {
    pub id: String,
    pub made_at: i64,
    pub visibility: String,
    pub status: String,
    pub lost_pp: Option<f64>,
}

#[derive(Serialize)]
struct Redeem<'a> {
    code: &'a str,
    verifier: &'a str,
}

#[derive(Default, Deserialize)]
struct ServerError {
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    retry_after: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestoreRequest {
    Maps(u32),
    Scores(u32),
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
pub struct RestoreCapacity {
    pub players: u32,
    pub per_minute: u32,
    pub remaining_today: u32,
}

pub struct Server<T> {
    transport: T,
    base: String,
    session: String,
    names: bool,
}

impl<T: Transport> Server<T> {
    pub fn new(transport: T, base: &str) -> Self {
        Self {
            transport,
            base: base.trim_end_matches('/').to_owned(),
            session: String::new(),
            names: false,
        }
    }

    pub fn with_names(mut self) -> Self {
        self.names = true;
        self
    }

    pub fn with_session(mut self, token: &str) -> Self {
        self.session = token.to_owned();
        self
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    pub fn login_url(&self, challenge: &str, port: u16) -> String {
        format!(
            "{}/api/v1/auth/start?challenge={}&port={port}",
            self.base,
            encode(challenge)
        )
    }

    pub fn redeem(&mut self, code: &str, verifier: &str) -> Result<Option<Login>, ApiError> {
        let url = format!("{}/api/v1/auth/token", self.base);
        let body = to_json(&url, &Redeem { code, verifier })?;
        let response = self
            .transport
            .post_json(&url, &body, "")
            .map_err(unreached)?;
        match response.status {
            200 => parse(&url, &response.body).map(Some),
            410 => Ok(None),
            status => Err(ApiError::Status { status, url }),
        }
    }

    pub fn restore(&mut self, owner: u32, request: RestoreRequest) -> Result<Vec<u8>, ApiError> {
        let (kind, value) = match request {
            RestoreRequest::Maps(offset) => ("maps", offset),
            RestoreRequest::Scores(id) => ("scores", id),
        };
        let url = format!("{}/api/v1/restore/{owner}/{kind}/{value}", self.base);
        self.restore_post(&url)
    }

    pub fn restore_estimate(&mut self, owner: u32) -> Result<RestoreCapacity, ApiError> {
        let url = format!("{}/api/v1/restore/{owner}/estimate", self.base);
        let body = self.restore_post(&url)?;
        from_server(&url, &body)
    }

    fn restore_post(&mut self, url: &str) -> Result<Vec<u8>, ApiError> {
        let response = self
            .transport
            .post_json(url, b"{}", &self.session)
            .map_err(unreached)?;
        owned(url, response)
    }

    pub fn logout(&mut self) -> Result<(), ApiError> {
        if self.session.is_empty() {
            return Ok(());
        }
        let url = format!("{}/api/auth/logout", self.base);
        let response = self
            .transport
            .post_json(&url, b"", &self.session)
            .map_err(unreached)?;
        match response.status {
            200..=299 => Ok(()),
            status => Err(ApiError::Status { status, url }),
        }
    }

    pub fn agree(&mut self, version: &str) -> Result<(), ApiError> {
        let url = format!("{}/api/v1/terms", self.base);
        let body = format!("{{\"version\":\"{version}\"}}");
        let response = self
            .transport
            .post_json(&url, body.as_bytes(), &self.session)
            .map_err(unreached)?;
        match response.status {
            200..=299 => Ok(()),
            status => Err(ApiError::Status { status, url }),
        }
    }

    pub fn report_scan(
        &mut self,
        version: &str,
        stages: &[&str],
        error: &str,
    ) -> Result<(), ApiError> {
        let url = format!("{}/api/v1/scan-reports", self.base);
        let system = match std::env::consts::OS {
            os @ ("linux" | "macos" | "windows") => os,
            _ => "other",
        };
        let body = to_json(
            &url,
            &serde_json::json!({"version": version, "system": system, "stages": stages, "error": error}),
        )?;
        let response = self
            .transport
            .post_json(&url, &body, &self.session)
            .map_err(unreached)?;
        match response.status {
            200..=299 => Ok(()),
            status => Err(ApiError::Status { status, url }),
        }
    }

    pub fn submit(&mut self, body: &[u8]) -> Result<Submission, ApiError> {
        if body.len() > MAX_SUBMISSION {
            return Err(ApiError::TooBig { bytes: body.len() });
        }
        let url = format!("{}/api/v1/submissions", self.base);
        let response = self
            .transport
            .post_json(&url, body, &self.session)
            .map_err(unreached)?;
        from_server(&url, &owned(&url, response)?)
    }

    pub fn publish(&mut self, id: &str) -> Result<Submission, ApiError> {
        self.show(id, "publish")
    }

    pub fn unpublish(&mut self, id: &str) -> Result<Submission, ApiError> {
        self.show(id, "unpublish")
    }

    pub fn upload_replay(
        &mut self,
        id: &str,
        row: usize,
        replay: &[u8],
    ) -> Result<String, ApiError> {
        if replay.len() > MAX_REPLAY {
            return Err(ApiError::ReplayTooBig {
                bytes: replay.len(),
            });
        }
        let url = format!(
            "{}/api/v1/submissions/{}/replays/{row}",
            self.base,
            encode(id)
        );
        let response = self
            .transport
            .put(&url, replay, &self.session)
            .map_err(unreached)?;
        if !(200..=299).contains(&response.status) {
            return Err(match refusal(&url, response) {
                ApiError::Status { status: 413, .. } => ApiError::ReplayTooBig {
                    bytes: replay.len(),
                },
                ApiError::Status { status, url } => ApiError::ServerStatus { status, url },
                other => other,
            });
        }
        from_server::<Attached>(&url, &response.body).map(|attached| attached.sha256)
    }

    pub fn upload_picture(&mut self, kind: &str, webp: &[u8]) -> Result<Picture, ApiError> {
        if webp.len() > MAX_PICTURE {
            return Err(ApiError::PictureTooBig { bytes: webp.len() });
        }
        let url = format!("{}/api/v1/images/{}", self.base, encode(kind));
        let response = self
            .transport
            .put(&url, webp, &self.session)
            .map_err(unreached)?;
        if !(200..=299).contains(&response.status) {
            return Err(match refusal(&url, response) {
                ApiError::ReplayQuota => ApiError::PictureQuota,
                ApiError::Status { status, url } => ApiError::ServerStatus { status, url },
                other => other,
            });
        }
        from_server(&url, &response.body)
    }

    pub fn delete_submission(&mut self, id: &str) -> Result<(), ApiError> {
        let url = format!("{}/api/v1/submissions/{}", self.base, encode(id));
        let response = self
            .transport
            .delete(&url, &self.session)
            .map_err(unreached)?;
        owned(&url, response).map(drop)
    }

    pub fn submissions(&mut self) -> Result<Vec<SubmissionInfo>, ApiError> {
        let url = format!("{}/api/v1/submissions", self.base);
        let response = self.transport.get(&url, &self.session).map_err(unreached)?;
        from_server(&url, &owned(&url, response)?)
    }

    fn show(&mut self, id: &str, action: &str) -> Result<Submission, ApiError> {
        let url = format!("{}/api/v1/submissions/{}/{action}", self.base, encode(id));
        let response = self
            .transport
            .post_json(&url, b"", &self.session)
            .map_err(unreached)?;
        from_server(&url, &owned(&url, response)?)
    }

    pub fn maps(&mut self, ids: &[u32], md5s: &[String]) -> Result<MapsAnswer, ApiError> {
        let url = format!("{}/api/v1/maps", self.base);
        let body = to_json(
            &url,
            &MapsQuestion {
                ids,
                md5s,
                names: self.names,
            },
        )?;
        let response = self
            .transport
            .post_json(&url, &body, &self.session)
            .map_err(unreached)?;
        match answer(&url, response)? {
            Some(body) => parse(&url, &body),
            None => Err(ApiError::Status { status: 404, url }),
        }
    }

    pub fn user_by(&mut self, key: UserKey, value: &str) -> Result<User, ApiError> {
        let url = format!(
            "{}/api/v1/osu/users/{}/osu?key={}",
            self.base,
            encode(value),
            key.as_str()
        );
        self.get_json(&url)?
            .ok_or(ApiError::Status { status: 404, url })
    }

    pub fn best_scores(&mut self, user_id: u32, offset: u32) -> Result<Vec<Score>, ApiError> {
        let url = format!(
            "{}/api/v1/osu/users/{user_id}/scores/best?mode=osu&limit={BEST_PAGE}&offset={offset}",
            self.base
        );
        Ok(self.get_json(&url)?.unwrap_or_default())
    }

    pub fn top_plays(&mut self, user_id: u32) -> Result<Vec<Score>, ApiError> {
        top_pages(|offset| self.best_scores(user_id, offset))
    }

    pub fn osu_file(&mut self, beatmap_id: u32) -> Result<Vec<u8>, ApiError> {
        let url = format!("{FILE_URL}/{beatmap_id}");
        let response = self.transport.get(&url, "")?;
        match response.status {
            200 => Ok(response.body),
            404 => Ok(Vec::new()),
            status => Err(ApiError::Status { status, url }),
        }
    }

    fn get_json<D: DeserializeOwned>(&mut self, url: &str) -> Result<Option<D>, ApiError> {
        let response = self.transport.get(url, &self.session).map_err(unreached)?;
        match answer(url, response)? {
            Some(body) => parse(url, &body).map(Some),
            None => Ok(None),
        }
    }
}

fn to_json<S: Serialize>(url: &str, value: &S) -> Result<Vec<u8>, ApiError> {
    serde_json::to_vec(value).map_err(|source| ApiError::Format {
        url: url.into(),
        source,
    })
}

fn unreached(error: ApiError) -> ApiError {
    match error {
        ApiError::Network(reason) => ApiError::Server(reason),
        other => other,
    }
}

fn answer(url: &str, response: Response) -> Result<Option<Vec<u8>>, ApiError> {
    match response.status {
        200 => Ok(Some(response.body)),
        404 => Ok(None),
        _ => Err(refusal(url, response)),
    }
}

fn owned(url: &str, response: Response) -> Result<Vec<u8>, ApiError> {
    match response.status {
        200..=299 => Ok(response.body),
        _ => Err(match refusal(url, response) {
            ApiError::Status { status: 400, .. } => ApiError::BadScan,
            ApiError::Status { status, url } => ApiError::ServerStatus { status, url },
            other => other,
        }),
    }
}

fn from_server<D: DeserializeOwned>(url: &str, body: &[u8]) -> Result<D, ApiError> {
    serde_json::from_slice(body).map_err(|source| ApiError::ServerFormat {
        url: url.into(),
        source,
    })
}

fn refusal(url: &str, response: Response) -> ApiError {
    let told: ServerError = serde_json::from_slice(&response.body).unwrap_or_default();
    match (response.status, told.error.as_deref()) {
        (429, Some("hourly_limit")) => ApiError::TooSoon {
            retry_after: told.retry_after.or(response.retry_after).unwrap_or(HOUR),
        },
        (429, _) => ApiError::Busy {
            retry_after: response
                .retry_after
                .filter(|seconds| *seconds > 0)
                .or(told.retry_after)
                .unwrap_or(60),
        },
        (503, Some("busy_today")) => ApiError::BusyToday,
        (503, Some("images_paused")) => ApiError::PicturesPaused {
            retry_after: told.retry_after.or(response.retry_after).unwrap_or(HOUR),
        },
        (503, Some("replays_paused")) => ApiError::ReplaysPaused {
            retry_after: told.retry_after.or(response.retry_after).unwrap_or(HOUR),
        },
        (400, Some("not_a_replay")) => ApiError::NotAReplay,
        (400, Some("replay_mismatch")) => ApiError::ReplayMismatch,
        (400, Some("replay_player")) => ApiError::NotYourReplay,
        (409, Some("replay_used")) => ApiError::ReplayUsed,
        (409, Some("quota")) => ApiError::ReplayQuota,
        (401, Some("login_required")) => ApiError::LoginRequired,
        (403, Some("not_your_scan")) => ApiError::NotYourScan,
        (403, Some("pictures_blocked")) => ApiError::PicturesBlocked,
        (403, Some("no_scan")) => ApiError::NoScan,
        (409, Some("no_potential_top")) => ApiError::NoPotentialTop,
        (404, Some("not_found")) => ApiError::NotOnServer,
        (404, Some("no_such_play")) => ApiError::NoSuchPlay,
        (status, _) => ApiError::Status {
            status,
            url: url.into(),
        },
    }
}

#[derive(Deserialize)]
struct Token {
    access_token: String,
}

#[derive(Deserialize)]
struct Attached {
    sha256: String,
}

#[derive(Deserialize)]
struct Beatmaps {
    beatmaps: Vec<Beatmap>,
}

fn parse<D: DeserializeOwned>(url: &str, body: &[u8]) -> Result<D, ApiError> {
    serde_json::from_slice(body).map_err(|source| ApiError::Format {
        url: url.into(),
        source,
    })
}

pub fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
                char::from(byte).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

#[derive(Clone)]
pub struct Http {
    agent: ureq::Agent,
}

pub fn upload_timeout(bytes: usize) -> Duration {
    UPLOAD_BASE + Duration::from_secs((bytes / SLOWEST_UPLOAD_BYTES_PER_SECOND) as u64)
}

impl Http {
    pub fn new(user_agent: &str) -> Self {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .user_agent(user_agent)
            .timeout_global(Some(Duration::from_secs(30)))
            .build();
        Self {
            agent: ureq::Agent::new_with_config(config),
        }
    }
}

impl Transport for Http {
    fn post_form(&mut self, url: &str, form: &[(&str, &str)]) -> Result<Response, ApiError> {
        let response = self
            .agent
            .post(url)
            .header("Accept", "application/json")
            .send_form(form.iter().copied())
            .map_err(network)?;
        read(response)
    }

    fn get(&mut self, url: &str, token: &str) -> Result<Response, ApiError> {
        let request = self.agent.get(url).header("Accept", "application/json");
        read(bearer(request, token).call().map_err(network)?)
    }

    fn post_json(&mut self, url: &str, body: &[u8], token: &str) -> Result<Response, ApiError> {
        let request = self
            .agent
            .post(url)
            .header("Accept", "application/json")
            .header("Content-Type", "application/json");
        read(bearer(request, token).send(body).map_err(network)?)
    }

    fn delete(&mut self, url: &str, token: &str) -> Result<Response, ApiError> {
        let request = self.agent.delete(url).header("Accept", "application/json");
        read(bearer(request, token).call().map_err(network)?)
    }

    fn put(&mut self, url: &str, body: &[u8], token: &str) -> Result<Response, ApiError> {
        let request = self
            .agent
            .put(url)
            .config()
            .timeout_global(Some(upload_timeout(body.len())))
            .build()
            .header("Accept", "application/json")
            .header("Content-Type", "application/octet-stream");
        read(bearer(request, token).send(body).map_err(network)?)
    }
}

fn bearer<B>(request: ureq::RequestBuilder<B>, token: &str) -> ureq::RequestBuilder<B> {
    if token.is_empty() {
        request
    } else {
        request.header("Authorization", format!("Bearer {token}"))
    }
}

fn read(mut response: ureq::http::Response<ureq::Body>) -> Result<Response, ApiError> {
    let status = response.status().as_u16();
    let retry_after = response
        .headers()
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse().ok());
    let body = if matches!(status, 204 | 205 | 304) {
        Vec::new()
    } else {
        response.body_mut().read_to_vec().map_err(network)?
    };
    Ok(Response {
        status,
        retry_after,
        body,
    })
}

fn network(error: ureq::Error) -> ApiError {
    ApiError::Network(error.to_string())
}

pub fn unix_time(iso: &str) -> Option<i64> {
    let (date, rest) = iso.split_once('T')?;
    let mut parts = date.split('-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    let (clock, zone) = rest.split_at_checked(8)?;
    let mut parts = clock.split(':').map(|part| part.parse::<i64>().ok());
    let (hour, minute, second) = (parts.next()??, parts.next()??, parts.next()??);
    let zone = zone.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match zone {
        "" | "Z" => 0,
        _ => {
            let sign = match zone.as_bytes()[0] {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let (hours, minutes) = zone[1..].split_once(':')?;
            sign * (hours.parse::<i64>().ok()? * 3600 + minutes.parse::<i64>().ok()? * 60)
        }
    };
    Some(days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second - offset)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::time::Duration;

    use super::{
        ApiError, Client, Credentials, Http, Login, MAX_PICTURE, MonthlyPlaycount, Picture,
        Response, Score, ScoreBeatmap, ScoreBeatmapset, ScoreStatistics, Server, Submission,
        SubmissionInfo, Transport, User, UserKey, UserStatistics, unix_time, upload_timeout,
    };

    #[derive(Default)]
    struct Fake {
        answers: VecDeque<Response>,
        requests: Vec<String>,
    }

    #[test]
    fn an_empty_answer_marked_as_gzip_is_read_as_empty() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut seen = Vec::new();
            let mut chunk = [0u8; 1024];
            while !seen.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = stream.read(&mut chunk).unwrap();
                seen.extend_from_slice(&chunk[..read]);
            }
            stream
                .write_all(b"HTTP/1.1 204 No Content\r\nContent-Encoding: gzip\r\n\r\n")
                .unwrap();
        });
        let answer = Http::new("test")
            .delete(&format!("http://{address}/api/v1/submissions/x"), "tok")
            .unwrap();
        server.join().unwrap();
        assert_eq!(answer.status, 204);
        assert!(answer.body.is_empty());
    }

    impl Fake {
        fn answer(mut self, status: u16, body: &str) -> Self {
            self.answers.push_back(Response {
                status,
                retry_after: (status == 429).then_some(0),
                body: body.as_bytes().to_vec(),
            });
            self
        }
    }

    impl Transport for Fake {
        fn post_form(&mut self, url: &str, form: &[(&str, &str)]) -> Result<Response, ApiError> {
            let fields: Vec<String> = form.iter().map(|(k, v)| format!("{k}={v}")).collect();
            self.requests
                .push(format!("POST {url} {}", fields.join("&")));
            Ok(self.answers.pop_front().expect("no scripted answer"))
        }

        fn get(&mut self, url: &str, token: &str) -> Result<Response, ApiError> {
            self.requests.push(format!("GET {url} bearer={token}"));
            Ok(self.answers.pop_front().expect("no scripted answer"))
        }

        fn post_json(&mut self, url: &str, body: &[u8], token: &str) -> Result<Response, ApiError> {
            self.requests.push(format!(
                "POST {url} bearer={token} {}",
                String::from_utf8_lossy(body)
            ));
            Ok(self.answers.pop_front().expect("no scripted answer"))
        }

        fn delete(&mut self, url: &str, token: &str) -> Result<Response, ApiError> {
            self.requests.push(format!("DELETE {url} bearer={token}"));
            Ok(self.answers.pop_front().expect("no scripted answer"))
        }

        fn put(&mut self, url: &str, body: &[u8], token: &str) -> Result<Response, ApiError> {
            self.requests
                .push(format!("PUT {url} bearer={token} {} bytes", body.len()));
            Ok(self.answers.pop_front().expect("no scripted answer"))
        }
    }

    fn server(fake: Fake) -> Server<Fake> {
        Server::new(fake, "https://api.test/")
    }

    struct Down;

    impl Transport for Down {
        fn post_form(&mut self, _: &str, _: &[(&str, &str)]) -> Result<Response, ApiError> {
            Err(ApiError::Network("refused".into()))
        }

        fn get(&mut self, _: &str, _: &str) -> Result<Response, ApiError> {
            Err(ApiError::Network("refused".into()))
        }

        fn post_json(&mut self, _: &str, _: &[u8], _: &str) -> Result<Response, ApiError> {
            Err(ApiError::Network("refused".into()))
        }

        fn delete(&mut self, _: &str, _: &str) -> Result<Response, ApiError> {
            Err(ApiError::Network("refused".into()))
        }

        fn put(&mut self, _: &str, _: &[u8], _: &str) -> Result<Response, ApiError> {
            Err(ApiError::Network("refused".into()))
        }
    }

    #[test]
    fn a_server_out_of_reach_is_named_and_osu_files_still_blame_osu() {
        let mut api = Server::new(Down, "https://api.test");
        let maps = api.maps(&[1], &[]).unwrap_err();
        assert_eq!(
            maps.to_string(),
            "cannot reach the osu!Scans server: refused"
        );
        let user = api.user_by(UserKey::Id, "7").unwrap_err();
        assert!(matches!(user, ApiError::Server(_)));
        let file = api.osu_file(1).unwrap_err();
        assert_eq!(file.to_string(), "cannot reach the osu! API: refused");
    }

    #[test]
    fn the_server_answers_known_missing_and_pending_maps() {
        let fake = Fake::default().answer(
            200,
            &format!(
                r#"{{"beatmaps":[{}],"missing_ids":[2],"missing_md5s":[],"pending_ids":[3],"pending_md5s":["abc"],"retry_after":5}}"#,
                beatmap_json(1)
            ),
        );
        let mut api = server(fake);
        let answer = api.maps(&[1, 2, 3], &["abc".to_owned()]).unwrap();
        assert_eq!(
            answer.beatmaps.iter().map(|map| map.id).collect::<Vec<_>>(),
            [1]
        );
        assert_eq!(answer.missing_ids, [2]);
        assert_eq!(answer.pending_ids, [3]);
        assert_eq!(answer.pending_md5s, ["abc"]);
        assert_eq!(answer.retry_after, Some(5));
        assert_eq!(
            api.transport.requests[0],
            r#"POST https://api.test/api/v1/maps bearer= {"ids":[1,2,3],"md5s":["abc"]}"#
        );
    }

    #[test]
    fn the_names_of_sets_come_only_when_asked_for() {
        let named = r#"{"beatmaps":[{"id":1,"beatmapset_id":20,"checksum":null,"status":"graveyard","beatmapset":{"status":"graveyard","ranked_date":null,"artist":"Camellia","title":"Ghost"}}],"missing_ids":[],"missing_md5s":[],"pending_ids":[],"pending_md5s":[],"retry_after":null}"#;
        let plain = named.replace(r#","artist":"Camellia","title":"Ghost""#, "");
        let mut api = server(Fake::default().answer(200, named)).with_names();
        let answer = api.maps(&[1], &[]).unwrap();
        assert_eq!(
            answer.beatmaps[0].beatmapset.as_ref().unwrap().name(),
            Some("Camellia - Ghost".to_owned())
        );
        assert_eq!(
            api.transport.requests[0],
            r#"POST https://api.test/api/v1/maps bearer= {"ids":[1],"md5s":[],"names":true}"#
        );
        let mut api = server(Fake::default().answer(200, &plain));
        let answer = api.maps(&[1], &[]).unwrap();
        assert_eq!(answer.beatmaps[0].beatmapset.as_ref().unwrap().name(), None);
    }

    #[test]
    fn a_busy_server_says_how_long_to_wait() {
        let mut fake = Fake::default();
        fake.answers.push_back(Response {
            status: 429,
            retry_after: Some(7),
            body: br#"{"retry_after":7}"#.to_vec(),
        });
        let mut api = server(fake.answer(503, r#"{"error":"busy_today"}"#));
        assert!(matches!(
            api.user_by(UserKey::Id, "7"),
            Err(ApiError::Busy { retry_after: 7 })
        ));
        let today = api.maps(&[1], &[]).unwrap_err();
        assert!(matches!(today, ApiError::BusyToday));
        assert_eq!(
            today.to_string(),
            "the osu!Scans server is busy today; add your own API keys to scan now"
        );
    }

    #[test]
    fn player_data_comes_from_the_server_without_a_token() {
        let fake = Fake::default()
            .answer(
                200,
                r#"{"id":7,"username":"Some Name","previous_usernames":[],"statistics":null}"#,
            )
            .answer(200, "[]");
        let mut api = server(fake);
        assert_eq!(api.user_by(UserKey::Username, "Some Name").unwrap().id, 7);
        assert!(api.best_scores(7, 100).unwrap().is_empty());
        assert_eq!(
            api.transport.requests,
            [
                "GET https://api.test/api/v1/osu/users/Some%20Name/osu?key=username bearer=",
                "GET https://api.test/api/v1/osu/users/7/scores/best?mode=osu&limit=100&offset=100 bearer=",
            ]
        );
    }

    #[test]
    fn osu_files_come_from_osu_without_a_token() {
        let fake = Fake::default().answer(200, "osu file format v14");
        let mut api = server(fake);
        assert_eq!(api.osu_file(5).unwrap(), b"osu file format v14");
        assert_eq!(
            api.transport.requests[0],
            "GET https://osu.ppy.sh/osu/5 bearer="
        );
    }

    #[test]
    fn the_session_goes_to_the_server_and_never_to_osu_files() {
        let fake = Fake::default()
            .answer(200, r#"{"beatmaps":[]}"#)
            .answer(
                200,
                r#"{"id":7,"username":"Some Name","previous_usernames":[],"statistics":null}"#,
            )
            .answer(200, "[]")
            .answer(200, "osu file format v14");
        let mut api = server(fake).with_session("s3cret");
        api.maps(&[1], &[]).unwrap();
        api.user_by(UserKey::Id, "7").unwrap();
        api.best_scores(7, 0).unwrap();
        api.osu_file(5).unwrap();
        assert_eq!(
            api.transport.requests,
            [
                r#"POST https://api.test/api/v1/maps bearer=s3cret {"ids":[1],"md5s":[]}"#,
                "GET https://api.test/api/v1/osu/users/7/osu?key=id bearer=s3cret",
                "GET https://api.test/api/v1/osu/users/7/scores/best?mode=osu&limit=100&offset=0 bearer=s3cret",
                "GET https://osu.ppy.sh/osu/5 bearer=",
            ]
        );
    }

    #[test]
    fn a_redeem_reads_the_session_or_expired() {
        let fake = Fake::default()
            .answer(200, r#"{"token":"tok","osu_id":7,"username":"Some Name"}"#)
            .answer(410, r#"{"error":"login_expired"}"#)
            .answer(400, r#"{"error":"bad_request"}"#);
        let mut api = server(fake);
        assert_eq!(
            api.redeem("code1", "verifier1").unwrap(),
            Some(Login {
                token: "tok".into(),
                osu_id: 7,
                username: "Some Name".into(),
            })
        );
        assert_eq!(api.redeem("code2", "verifier2").unwrap(), None);
        assert!(matches!(
            api.redeem("code3", "verifier3"),
            Err(ApiError::Status { status: 400, .. })
        ));
        assert_eq!(
            api.transport.requests[0],
            r#"POST https://api.test/api/v1/auth/token bearer= {"code":"code1","verifier":"verifier1"}"#
        );
    }

    #[test]
    fn a_401_from_the_server_asks_to_log_in() {
        let required = r#"{"error":"login_required"}"#;
        let mut api = server(Fake::default().answer(401, required).answer(401, required));
        let maps = api.maps(&[1], &[]).unwrap_err();
        assert!(matches!(maps, ApiError::LoginRequired));
        assert_eq!(
            maps.to_string(),
            "your osu! login has expired; log in again"
        );
        assert!(matches!(
            api.user_by(UserKey::Id, "7"),
            Err(ApiError::LoginRequired)
        ));
    }

    #[test]
    fn the_login_url_carries_the_challenge_and_the_port() {
        assert_eq!(
            server(Fake::default()).login_url("ab12", 53682),
            "https://api.test/api/v1/auth/start?challenge=ab12&port=53682"
        );
    }

    #[test]
    fn logging_out_revokes_the_session_on_the_server() {
        let mut api = server(Fake::default().answer(204, "")).with_session("tok");
        api.logout().unwrap();
        assert_eq!(
            api.transport.requests,
            ["POST https://api.test/api/auth/logout bearer=tok "]
        );
        server(Fake::default()).logout().unwrap();
    }

    #[test]
    fn agreeing_to_the_terms_sends_their_version_with_the_session() {
        let mut api = server(Fake::default().answer(204, "")).with_session("tok");
        api.agree("2026-11-29").unwrap();
        assert_eq!(
            api.transport.requests,
            [r#"POST https://api.test/api/v1/terms bearer=tok {"version":"2026-11-29"}"#]
        );
        let mut old = server(Fake::default().answer(404, "")).with_session("tok");
        assert!(matches!(
            old.agree("2026-11-29"),
            Err(ApiError::Status { status: 404, .. })
        ));
    }

    #[test]
    fn scan_reports_post_only_structured_fields_and_do_not_retry() {
        let mut api = server(Fake::default().answer(429, "")).with_session("tok");
        assert!(matches!(
            api.report_scan("7.27.2", &["start", "pp"], "access"),
            Err(ApiError::Status { status: 429, .. })
        ));
        assert_eq!(api.transport.requests.len(), 1);
        let sent = api.transport.requests[0]
            .strip_prefix("POST https://api.test/api/v1/scan-reports bearer=tok ")
            .unwrap();
        let data: serde_json::Value = serde_json::from_str(sent).unwrap();
        assert_eq!(data.as_object().unwrap().len(), 4);
        assert_eq!(data["stages"], serde_json::json!(["start", "pp"]));
        assert_eq!(data["error"], "access");
        assert_eq!(data["version"], "7.27.2");
    }

    #[test]
    fn a_submit_posts_the_body_with_the_session_and_reads_the_answer() {
        let fake = Fake::default().answer(
            201,
            r#"{"id":"abc","visibility":"private","status":"unverified"}"#,
        );
        let mut api = server(fake).with_session("tok");
        assert_eq!(
            api.submit(br#"{"scan":1}"#).unwrap(),
            Submission {
                id: "abc".into(),
                visibility: "private".into(),
                status: "unverified".into(),
            }
        );
        assert_eq!(
            api.transport.requests,
            [r#"POST https://api.test/api/v1/submissions bearer=tok {"scan":1}"#]
        );
    }

    #[test]
    fn the_servers_refusals_have_their_own_errors() {
        let fake = Fake::default()
            .answer(429, r#"{"error":"hourly_limit","retry_after":1790}"#)
            .answer(403, r#"{"error":"not_your_scan"}"#)
            .answer(409, r#"{"error":"no_potential_top"}"#)
            .answer(401, r#"{"error":"login_required"}"#);
        let mut api = server(fake).with_session("tok");
        let soon = api.submit(b"{}").unwrap_err();
        assert!(matches!(soon, ApiError::TooSoon { retry_after: 1790 }));
        assert_eq!(
            soon.to_string(),
            "you can send five new scans an hour; try again in 30 min"
        );
        let other = api.submit(b"{}").unwrap_err();
        assert!(matches!(other, ApiError::NotYourScan));
        assert_eq!(other.to_string(), "this scan belongs to another player");
        let bare = api.publish("abc").unwrap_err();
        assert!(matches!(bare, ApiError::NoPotentialTop));
        assert_eq!(
            bare.to_string(),
            "this scan has no Potential Top to publish"
        );
        assert!(matches!(api.submissions(), Err(ApiError::LoginRequired)));
    }

    #[test]
    fn publish_unpublish_delete_and_the_list_use_the_owner_routes() {
        let fake = Fake::default()
            .answer(200, r#"{"id":"abc","visibility":"public","status":"unverified"}"#)
            .answer(200, r#"{"id":"abc","visibility":"private","status":"unverified"}"#)
            .answer(204, "")
            .answer(
                200,
                r#"[{"id":"abc","made_at":1800000000,"created_at":1800000100,"visibility":"public","status":"verified","current_pp":1000,"potential_pp":1054.5,"lost_pp":54.5,"lost_total":2,"lost_ranked":2},{"id":"def","made_at":1800000200,"created_at":1800000300,"visibility":"private","status":"unverified","current_pp":null,"potential_pp":null,"lost_pp":null,"lost_total":0,"lost_ranked":0}]"#,
            );
        let mut api = server(fake).with_session("tok");
        assert_eq!(api.publish("abc").unwrap().visibility, "public");
        assert_eq!(api.unpublish("abc").unwrap().visibility, "private");
        api.delete_submission("abc").unwrap();
        assert_eq!(
            api.submissions().unwrap(),
            [
                SubmissionInfo {
                    id: "abc".into(),
                    made_at: 1_800_000_000,
                    visibility: "public".into(),
                    status: "verified".into(),
                    lost_pp: Some(54.5),
                },
                SubmissionInfo {
                    id: "def".into(),
                    made_at: 1_800_000_200,
                    visibility: "private".into(),
                    status: "unverified".into(),
                    lost_pp: None,
                },
            ]
        );
        assert_eq!(
            api.transport.requests,
            [
                "POST https://api.test/api/v1/submissions/abc/publish bearer=tok ",
                "POST https://api.test/api/v1/submissions/abc/unpublish bearer=tok ",
                "DELETE https://api.test/api/v1/submissions/abc bearer=tok",
                "GET https://api.test/api/v1/submissions bearer=tok",
            ]
        );
    }

    #[test]
    fn a_scan_gone_from_the_server_has_its_own_error() {
        let fake = Fake::default()
            .answer(404, r#"{"error":"not_found"}"#)
            .answer(404, r#"{"error":"not_found"}"#);
        let mut api = server(fake).with_session("tok");
        let gone = api.unpublish("abc").unwrap_err();
        assert!(matches!(gone, ApiError::NotOnServer));
        assert_eq!(
            gone.to_string(),
            "this scan is no longer on the osu!Scans server"
        );
        assert!(matches!(
            api.delete_submission("abc"),
            Err(ApiError::NotOnServer)
        ));
    }

    #[test]
    fn a_replay_is_put_for_its_row_and_answers_its_hash() {
        let fake = Fake::default().answer(200, r#"{"sha256":"ab12"}"#);
        let mut api = server(fake).with_session("tok");
        assert_eq!(api.upload_replay("abc", 3, b"osr!").unwrap(), "ab12");
        assert_eq!(
            api.transport.requests,
            ["PUT https://api.test/api/v1/submissions/abc/replays/3 bearer=tok 4 bytes"]
        );
    }

    #[test]
    fn a_picture_is_put_by_its_kind_and_answers_its_links() {
        let fake = Fake::default()
            .answer(
                200,
                r#"{"url":"https://replays.test/i/7/lost-0123456789ab.webp","page":"https://site.test/pictures/7"}"#,
            );
        let mut api = server(fake).with_session("tok");
        assert_eq!(
            api.upload_picture("lost", b"RIFF").unwrap(),
            Picture {
                url: "https://replays.test/i/7/lost-0123456789ab.webp".into(),
                page: "https://site.test/pictures/7".into(),
            }
        );
        assert_eq!(
            api.transport.requests,
            ["PUT https://api.test/api/v1/images/lost bearer=tok 4 bytes"]
        );
    }

    #[test]
    fn the_servers_reasons_for_refusing_a_picture_are_kept() {
        let fake = Fake::default()
            .answer(503, r#"{"error":"images_paused","retry_after":3600}"#)
            .answer(401, r#"{"error":"login_required"}"#)
            .answer(409, r#"{"error":"quota"}"#)
            .answer(413, r#"{"error":"too_big"}"#)
            .answer(403, r#"{"error":"pictures_blocked"}"#)
            .answer(403, r#"{"error":"no_scan"}"#);
        let mut api = server(fake).with_session("tok");
        let mut next = || api.upload_picture("badge", b"RIFF").unwrap_err();
        let paused = next();
        assert!(matches!(
            paused,
            ApiError::PicturesPaused { retry_after: 3600 }
        ));
        assert_eq!(
            paused.to_string(),
            "the osu!Scans server takes no new pictures right now; try again later"
        );
        assert!(matches!(next(), ApiError::LoginRequired));
        assert!(matches!(next(), ApiError::PictureQuota));
        assert!(matches!(next(), ApiError::ServerStatus { status: 413, .. }));
        let blocked = next();
        assert!(matches!(blocked, ApiError::PicturesBlocked));
        assert_eq!(
            blocked.to_string(),
            "the osu!Scans server takes no pictures from your account"
        );
        let without_scan = next();
        assert!(matches!(without_scan, ApiError::NoScan));
        assert_eq!(
            without_scan.to_string(),
            "make a scan while you are logged in first"
        );
        let huge = vec![0; MAX_PICTURE + 1];
        let too_big = server(Fake::default())
            .upload_picture("lost", &huge)
            .unwrap_err();
        assert!(matches!(too_big, ApiError::PictureTooBig { .. }));
        assert!(
            too_big.to_string().ends_with("set fewer Plays on pictures"),
            "{too_big}"
        );
    }

    #[test]
    fn the_servers_reasons_for_refusing_a_replay_are_kept() {
        let fake = Fake::default()
            .answer(400, r#"{"error":"not_a_replay"}"#)
            .answer(400, r#"{"error":"replay_mismatch"}"#)
            .answer(400, r#"{"error":"replay_player"}"#)
            .answer(409, r#"{"error":"replay_used"}"#)
            .answer(409, r#"{"error":"quota"}"#)
            .answer(503, r#"{"error":"replays_paused","retry_after":3600}"#)
            .answer(413, r#"{"error":"too_big"}"#)
            .answer(404, r#"{"error":"not_found"}"#)
            .answer(404, r#"{"error":"no_such_play"}"#);
        let mut api = server(fake).with_session("tok");
        let mut next = || api.upload_replay("abc", 0, b"osr!").unwrap_err();
        assert!(matches!(next(), ApiError::NotAReplay));
        assert!(matches!(next(), ApiError::ReplayMismatch));
        assert!(matches!(next(), ApiError::NotYourReplay));
        assert!(matches!(next(), ApiError::ReplayUsed));
        assert!(matches!(next(), ApiError::ReplayQuota));
        let paused = next();
        assert!(matches!(
            paused,
            ApiError::ReplaysPaused { retry_after: 3600 }
        ));
        assert_eq!(
            paused.to_string(),
            "the osu!Scans server takes no new replays right now; they will go out later"
        );
        assert!(matches!(next(), ApiError::ReplayTooBig { bytes: 4 }));
        assert!(matches!(next(), ApiError::NotOnServer));
        assert!(matches!(next(), ApiError::NoSuchPlay));
    }

    #[test]
    fn a_bigger_replay_gets_more_time_to_upload() {
        assert_eq!(upload_timeout(0), Duration::from_secs(30));
        assert_eq!(upload_timeout(4 * 1024 * 1024), Duration::from_secs(158));
    }

    #[test]
    fn a_replay_too_big_for_the_server_is_not_sent() {
        let mut api = server(Fake::default()).with_session("tok");
        let error = api
            .upload_replay("abc", 0, &vec![0; 4 * 1024 * 1024 + 1])
            .unwrap_err();
        assert!(matches!(error, ApiError::ReplayTooBig { .. }));
        assert_eq!(
            error.to_string(),
            "this replay is too big to share (4.0 MB; the server takes 4 MB)"
        );
        assert!(api.transport.requests.is_empty());
    }

    #[test]
    fn a_scan_too_big_for_the_server_is_not_sent() {
        let mut api = server(Fake::default()).with_session("tok");
        let error = api.submit(&vec![b' '; 4 * 1024 * 1024 + 1]).unwrap_err();
        assert!(matches!(error, ApiError::TooBig { .. }));
        assert_eq!(
            error.to_string(),
            "this scan is too big to send (4.0 MB; the server takes 4 MB)"
        );
        assert!(api.transport.requests.is_empty());
    }

    #[test]
    fn a_scan_of_up_to_4_mb_goes_to_the_server() {
        let mut api = server(Fake::default().answer(500, "{}")).with_session("tok");
        let _ = api.submit(&vec![b' '; 3 * 1024 * 1024]);
        assert_eq!(api.transport.requests.len(), 1);
        assert_eq!(super::MAX_SUBMISSION, 4 * 1024 * 1024);
    }

    #[test]
    fn other_answers_on_submissions_name_the_osu_scans_server() {
        let fake = Fake::default()
            .answer(400, r#"{"error":"bad_request"}"#)
            .answer(500, "oops")
            .answer(200, "not json");
        let mut api = server(fake).with_session("tok");
        assert_eq!(
            api.submit(b"{}").unwrap_err().to_string(),
            "the osu!Scans server refused this scan"
        );
        assert_eq!(
            api.publish("abc").unwrap_err().to_string(),
            "the osu!Scans server answered 500 for https://api.test/api/v1/submissions/abc/publish"
        );
        assert_eq!(
            api.submissions().unwrap_err().to_string(),
            "unexpected answer from the osu!Scans server for https://api.test/api/v1/submissions"
        );
    }

    const TOKEN: &str = r#"{"token_type":"Bearer","expires_in":86400,"access_token":"t1"}"#;
    const TOKEN_2: &str = r#"{"token_type":"Bearer","expires_in":86400,"access_token":"t2"}"#;

    fn beatmap_json(id: u32) -> String {
        format!(
            r#"{{"id":{id},"checksum":"md5-{id}","status":"ranked","beatmapset":{{"status":"ranked","ranked_date":"2014-08-05T13:02:24Z"}},"failtimes":{{"fail":[0]}}}}"#
        )
    }

    fn client(fake: Fake) -> Client<Fake> {
        Client::new(
            fake,
            Credentials {
                client_id: "123".into(),
                client_secret: "secret".into(),
            },
        )
        .with_pause(Duration::ZERO)
    }

    #[test]
    fn token_is_requested_once_and_sent_as_bearer() {
        let fake = Fake::default()
            .answer(200, TOKEN)
            .answer(200, &format!(r#"{{"beatmaps":[{}]}}"#, beatmap_json(1)))
            .answer(404, r#"{"error":null}"#);
        let mut api = client(fake);
        assert_eq!(api.beatmaps(&[1]).unwrap()[0].id, 1);
        assert_eq!(api.lookup("abc").unwrap(), None);
        assert_eq!(
            api.transport.requests,
            [
                "POST https://osu.ppy.sh/oauth/token client_id=123&client_secret=secret&grant_type=client_credentials&scope=public",
                "GET https://osu.ppy.sh/api/v2/beatmaps?ids[]=1 bearer=t1",
                "GET https://osu.ppy.sh/api/v2/beatmaps/lookup?checksum=abc bearer=t1",
            ]
        );
    }

    #[test]
    fn beatmaps_are_asked_for_in_batches_of_fifty() {
        let ids: Vec<u32> = (1..=120).collect();
        let mut fake = Fake::default().answer(200, TOKEN);
        for chunk in ids.chunks(50) {
            let maps: Vec<String> = chunk.iter().map(|&id| beatmap_json(id)).collect();
            fake = fake.answer(200, &format!(r#"{{"beatmaps":[{}]}}"#, maps.join(",")));
        }
        let mut api = client(fake);
        let maps = api.beatmaps(&ids).unwrap();
        assert_eq!(maps.len(), 120);
        let per_request: Vec<usize> = api.transport.requests[1..]
            .iter()
            .map(|r| r.matches("ids[]=").count())
            .collect();
        assert_eq!(per_request, [50, 50, 20]);
    }

    #[test]
    fn expired_token_is_renewed_once() {
        let fake = Fake::default()
            .answer(200, TOKEN)
            .answer(401, "{}")
            .answer(200, TOKEN_2)
            .answer(200, &format!(r#"{{"beatmaps":[{}]}}"#, beatmap_json(7)));
        let mut api = client(fake);
        assert_eq!(api.beatmaps(&[7]).unwrap()[0].id, 7);
        assert!(api.transport.requests[3].ends_with("bearer=t2"));
    }

    #[test]
    fn rate_limit_answer_is_waited_out() {
        let fake = Fake::default()
            .answer(200, TOKEN)
            .answer(429, "{}")
            .answer(200, &format!(r#"{{"beatmaps":[{}]}}"#, beatmap_json(3)));
        assert_eq!(client(fake).beatmaps(&[3]).unwrap()[0].id, 3);
    }

    #[test]
    fn server_errors_are_reported() {
        let fake = Fake::default().answer(200, TOKEN).answer(500, "oops");
        assert!(matches!(
            client(fake).beatmaps(&[1]),
            Err(ApiError::Status { status: 500, .. })
        ));
    }

    #[test]
    fn user_is_looked_up_by_name_with_previous_names() {
        let fake = Fake::default().answer(200, TOKEN).answer(
            200,
            r#"{"id":42,"username":"New Name","previous_usernames":["Old"],"country_code":"KZ","beatmap_playcounts_count":210}"#,
        );
        let mut api = client(fake);
        assert_eq!(
            api.user("New Name").unwrap(),
            User {
                id: 42,
                username: "New Name".into(),
                previous_usernames: vec!["Old".into()],
                statistics: None,
                monthly_playcounts: Vec::new(),
                beatmap_playcounts_count: Some(210),
                rank_highest: None,
                rank_history: None,
            }
        );
        assert_eq!(
            api.transport.requests[1],
            "GET https://osu.ppy.sh/api/v2/users/New%20Name/osu?key=username bearer=t1"
        );
    }

    #[test]
    fn an_id_is_looked_up_by_id() {
        let fake = Fake::default()
            .answer(200, TOKEN)
            .answer(200, r#"{"id":12345,"username":"Real Name"}"#);
        let mut api = client(fake);
        let user = api.user_by(UserKey::Id, "12345").unwrap();
        assert_eq!(user.username, "Real Name");
        assert_eq!(
            api.transport.requests[1],
            "GET https://osu.ppy.sh/api/v2/users/12345/osu?key=id bearer=t1"
        );
    }

    #[test]
    fn iso_timestamps_become_unix_seconds() {
        for (iso, expected) in [
            ("2014-08-05T13:02:24Z", Some(1_407_243_744)),
            ("2024-10-09T10:47:02+00:00", Some(1_728_470_822)),
            ("2000-02-29T00:00:00Z", Some(951_782_400)),
            ("1969-12-31T23:59:59Z", Some(-1)),
            ("not a date", None),
        ] {
            assert_eq!(unix_time(iso), expected, "{iso}");
        }
    }

    fn score_json(id: u64) -> String {
        format!(
            r#"{{"id":{id},"pp":412.3,"accuracy":0.9865,"mods":["HD","DT"],"score":52083331,"max_combo":1234,"rank":"A","created_at":"2024-09-03T23:39:00Z","statistics":{{"count_300":900,"count_100":20,"count_50":1,"count_miss":2,"count_geki":0,"count_katu":0}},"beatmap":{{"id":4633040,"version":"Extra","checksum":"abc","status":"ranked"}},"beatmapset":{{"id":2190501,"artist":"Drop","title":"Granat","creator":"Sotarks","status":"ranked"}},"weight":{{"percentage":100,"pp":412.3}}}}"#
        )
    }

    #[test]
    fn best_scores_asks_one_page_of_100() {
        let fake = Fake::default()
            .answer(200, TOKEN)
            .answer(200, &format!("[{}]", score_json(4680387838)));
        let mut api = client(fake);
        let scores = api.best_scores(7, 100).unwrap();
        assert_eq!(
            api.transport.requests[1],
            "GET https://osu.ppy.sh/api/v2/users/7/scores/best?mode=osu&limit=100&offset=100 bearer=t1"
        );
        assert_eq!(
            scores,
            vec![Score {
                id: 4680387838,
                best_id: None,
                kind: String::new(),
                pp: Some(412.3),
                accuracy: 0.9865,
                mods: vec!["HD".into(), "DT".into()],
                score: 52083331,
                max_combo: 1234,
                rank: "A".into(),
                created_at: "2024-09-03T23:39:00Z".into(),
                statistics: ScoreStatistics {
                    count_300: 900,
                    count_100: 20,
                    count_50: 1,
                    count_miss: 2,
                },
                beatmap: ScoreBeatmap {
                    id: 4633040,
                    version: "Extra".into(),
                    checksum: Some("abc".into()),
                },
                beatmapset: ScoreBeatmapset {
                    id: 2190501,
                    artist: "Drop".into(),
                    title: "Granat".into(),
                    creator: "Sotarks".into(),
                },
            }]
        );
    }

    #[test]
    fn the_page_of_a_score_tells_stable_ids_from_lazer_ids() {
        let page = |id: u64, best_id: Option<u64>, kind: &str| {
            let json = score_json(id).replacen(
                '{',
                &format!(
                    r#"{{"best_id":{},"type":"{kind}","#,
                    best_id.map_or_else(|| "null".to_owned(), |id| id.to_string())
                ),
                1,
            );
            serde_json::from_str::<Score>(&json).unwrap().page()
        };
        assert_eq!(
            page(4_973_600_436, Some(4_973_600_436), "score_best_osu").as_deref(),
            Some("osu/4973600436")
        );
        assert_eq!(
            page(7_563_525_891, None, "solo_score").as_deref(),
            Some("7563525891")
        );
        assert_eq!(page(12, None, "score_osu"), None);
        assert_eq!(page(0, Some(0), "score_best_osu"), None);
        assert_eq!(
            serde_json::from_str::<Score>(&score_json(5))
                .unwrap()
                .page(),
            None
        );
    }

    #[test]
    fn a_user_tells_the_best_rank_and_the_last_90_days_when_osu_knows_them() {
        let user = |extra: &str| {
            serde_json::from_str::<User>(&format!(r#"{{"id":7,"username":"Name"{extra}}}"#))
                .unwrap()
        };
        let known = user(
            r#","rank_highest":{"rank":1,"updated_at":"2022-03-03T10:00:00Z"},"rank_history":{"mode":"osu","data":[7,5,4]}"#,
        );
        assert_eq!(
            known.rank_highest,
            Some(super::RankHighest {
                rank: 1,
                updated_at: "2022-03-03T10:00:00Z".into(),
            })
        );
        assert_eq!(known.rank_history.unwrap().data, [7, 5, 4]);
        let unknown = user(r#","rank_highest":null,"rank_history":null"#);
        assert_eq!((unknown.rank_highest, unknown.rank_history), (None, None));
        assert_eq!(user("").rank_highest, None);
    }

    #[test]
    fn a_player_without_scores_gets_an_empty_page() {
        let fake = Fake::default().answer(200, TOKEN).answer(200, "[]");
        assert_eq!(client(fake).best_scores(7, 0).unwrap(), vec![]);
    }

    #[test]
    fn top_plays_stops_after_a_short_page() {
        let fake = Fake::default()
            .answer(200, TOKEN)
            .answer(200, &format!("[{}]", score_json(1)));
        let mut api = client(fake);
        assert_eq!(api.top_plays(7).unwrap().len(), 1);
        assert_eq!(api.transport.requests.len(), 2);
    }

    #[test]
    fn top_plays_asks_again_after_a_full_page_and_accepts_an_empty_one() {
        let page = vec![score_json(1); super::BEST_PAGE as usize].join(",");
        let fake = Fake::default()
            .answer(200, TOKEN)
            .answer(200, &format!("[{page}]"))
            .answer(200, "[]");
        let mut api = client(fake);
        assert_eq!(api.top_plays(7).unwrap().len(), super::BEST_PAGE as usize);
        assert_eq!(api.transport.requests.len(), 3);
        assert!(api.transport.requests[2].contains("offset=100"));
    }

    #[test]
    fn user_carries_its_plays_a_month() {
        let fake = Fake::default().answer(200, TOKEN).answer(
            200,
            r#"{"id":42,"username":"Name","monthly_playcounts":[{"start_date":"2016-07-01","count":12},{"start_date":"2016-08-01","count":340}]}"#,
        );
        assert_eq!(
            client(fake).user("Name").unwrap().monthly_playcounts,
            vec![
                MonthlyPlaycount {
                    start_date: "2016-07-01".into(),
                    count: 12,
                },
                MonthlyPlaycount {
                    start_date: "2016-08-01".into(),
                    count: 340,
                },
            ]
        );
    }

    #[test]
    fn user_carries_pp_accuracy_and_rank() {
        let fake = Fake::default().answer(200, TOKEN).answer(
            200,
            r#"{"id":42,"username":"Name","statistics":{"pp":8557.1,"hit_accuracy":98.3758,"global_rank":14856,"play_count":1}}"#,
        );
        assert_eq!(
            client(fake).user("Name").unwrap().statistics,
            Some(UserStatistics {
                pp: 8557.1,
                hit_accuracy: 98.3758,
                global_rank: Some(14856),
            })
        );
    }

    #[test]
    fn osu_file_returns_the_raw_bytes() {
        let fake = Fake::default()
            .answer(200, TOKEN)
            .answer(200, "osu file format v14");
        let mut api = client(fake);
        assert_eq!(api.osu_file(5).unwrap(), b"osu file format v14");
        assert_eq!(
            api.transport.requests[1],
            "GET https://osu.ppy.sh/osu/5 bearer=t1"
        );
    }
}
