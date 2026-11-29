//! 连接自建的账本 + AI 调用代理服务器（仓库根目录 server/）。
//!
//! 存在的理由：这个客户端此前把大模型 key 直接编译进分发出去的软件包里，
//! 被人拆出来盗刷过一次真实发生的事故。现在真实 key 只活在服务器的环境
//! 变量里，这个模块只发"我要生成什么"，从来碰不到能直接花钱的凭证。
//! 余额/激活码也一并收进了服务器（见 server/src/ledger.rs），这里不再有
//! 本地的"权威余额"这回事——本模块的返回值就是当前唯一作数的答案。
//!
//! 走的是自签名证书 + 客户端证书锁定，不是公共 CA——服务器部署在国内裸 IP
//! 机房，没有域名/备案。`tls_built_in_root_certs(false)` + `add_root_certificate`
//! 这个组合是真正意义上的锁定："只信任内置的这几张（主证书 + 离线备用证书），
//! 其它一律拒绝"，不是"额外多信任几个"；已经用真实 TLS 握手验证过这个组合能正确工作
//! （见 server/tests/tls_pinning.rs）。

use crate::ai::{AiUsage, ChatTurn};
use crate::session;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// 服务器地址，含端口。必须和证书的 IP SAN 是同一个 IP，否则握手直接失败
/// （这是设计如此——对不上就该拒绝，不能悄悄放行）。
const SERVER_BASE: &str = "https://120.26.175.121:8443";

/// 测试逃生舱，同 `pinned_certs_pem`：设了这个环境变量就用它代替内置地址，
/// 让 tests/ 下的集成测试能指向本地起的临时测试服务器，而不必连生产地址。
fn server_base() -> String {
    std::env::var("SOUL_LANTERN_SERVER_BASE").unwrap_or_else(|_| SERVER_BASE.to_string())
}

/// 锁定的证书公钥（PEM），来自服务器上 generate.sh 现场生成的 server.crt
/// （私钥留在服务器上，从未经过这里）。已核对 SAN 是 IP:120.26.175.121、
/// basicConstraints 是 CA:FALSE（不是早前踩过的 CaUsedAsEndEntity 那个坑）。
const PRIMARY_CERT_PEM: &str = r#"-----BEGIN CERTIFICATE-----
MIIBvTCCAWKgAwIBAgIUVhcCDUQFkiyA4NZdNFAz+LmngucwCgYIKoZIzj0EAwIw
GTEXMBUGA1UEAwwOMTIwLjI2LjE3NS4xMjEwHhcNMjYwODEwMTIxNTAyWhcNNDYw
ODA1MTIxNTAyWjAZMRcwFQYDVQQDDA4xMjAuMjYuMTc1LjEyMTBZMBMGByqGSM49
AgEGCCqGSM49AwEHA0IABKTtZ2fmCxZyqYSp8UTNAr1FcH8dW4OMsyCq8jeDVX1F
qX/MUmhP4VaQ7vli6Y3BpFfPlYFKY2tlr7lEz47ScSijgYcwgYQwHQYDVR0OBBYE
FGW0U9WJSAUO/CWlP8QP+SEZTFe4MB8GA1UdIwQYMBaAFGW0U9WJSAUO/CWlP8QP
+SEZTFe4MA8GA1UdEQQIMAaHBHgar3kwDAYDVR0TAQH/BAIwADAOBgNVHQ8BAf8E
BAMCBaAwEwYDVR0lBAwwCgYIKwYBBQUHAwEwCgYIKoZIzj0EAwIDSQAwRgIhAOmb
AGZkXgptheFQ73NyscnWdNew9Pv5CJW5IXAqndn0AiEA+Bo5zYfdCNEPw62aMkrH
qXn++VziEGlP1US9zfaXJw0=
-----END CERTIFICATE-----"#;

/// 备用证书。**平时服务器上不用它**，私钥离线保管、不在服务器上也不在任何仓库里。
///
/// 存在的理由：这个客户端没有自动更新，锁定的证书一换，所有已发出去的客户端
/// 立刻全部失联。只锁一张的话，主证书私钥一旦泄露或丢失（服务器被入侵、磁盘坏、
/// 误删），唯一的办法就是发新客户端、等所有人重装。预先把第二张也编进来，
/// 出事时服务器把 TLS_CERT/TLS_KEY 换成这一对，老客户端照样能连。
///
/// 由开发者在自己电脑上生成（私钥从未经过任何服务器或本仓库）。
/// 同样核对过 SAN=IP:120.26.175.121、CA:FALSE，有效期到 2046-09。
/// SHA-256 指纹 49:A1:01:B7:…:F0:D4:54（完整值见服务端仓库 deploy/CONFIG.md）。
const BACKUP_CERT_PEM: &str = r#"-----BEGIN CERTIFICATE-----
MIIBuzCCAWKgAwIBAgIUMEtODo93tv+Qx/7N180WkjcaiXQwCgYIKoZIzj0EAwIw
GTEXMBUGA1UEAwwOMTIwLjI2LjE3NS4xMjEwHhcNMjYwOTI2MDQ0NjMwWhcNNDYw
OTIxMDQ0NjMwWjAZMRcwFQYDVQQDDA4xMjAuMjYuMTc1LjEyMTBZMBMGByqGSM49
AgEGCCqGSM49AwEHA0IABBimKSUdbjswrBEWilFGU6qrOYu5703SNH5NliYKnB+t
KV5wjGDzMNsr1QHcpF9DHg1wSDR2Vzv+Gq0HAJ63EZKjgYcwgYQwHQYDVR0OBBYE
FLJgsLauT+0YNn9wIgWSxJuCEaiCMB8GA1UdIwQYMBaAFLJgsLauT+0YNn9wIgWS
xJuCEaiCMA8GA1UdEQQIMAaHBHgar3kwDAYDVR0TAQH/BAIwADAOBgNVHQ8BAf8E
BAMCBaAwEwYDVR0lBAwwCgYIKwYBBQUHAwEwCgYIKoZIzj0EAwIDRwAwRAIgD3Og
tqQ0dXe9wtHVv8z4CdEeX3lEhICuJkZoC/IfFpkCIAOSQwr91PfMrUCyyOBADiDq
3x5M0WNyYudGIyEu+QBM
-----END CERTIFICATE-----"#;

/// 客户端信任的全部证书。服务器出示其中**任意一张**都能握手，其它一律拒绝。
const PINNED_CERT_PEMS: [&str; 2] = [PRIMARY_CERT_PEM, BACKUP_CERT_PEM];

/// 测试 / 联调用的逃生舱：设了这个环境变量就读文件内容代替内置的
/// `PINNED_CERT_PEMS`，正常发布的客户端不会设这个变量，走的还是编译进去的
/// 那几份。这里存在的唯一理由是 tests/ 下的集成测试要用一张现场生成的临时
/// 证书验证整条链路，不能也不该为了测试去改动打包进正式客户端的那个常量。
/// 文件里可以放多张证书（直接首尾拼接），和内置的多张一样对待。
fn pinned_certs_pem() -> String {
    std::env::var("SOUL_LANTERN_PINNED_CERT_FILE")
        .ok()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_else(|| PINNED_CERT_PEMS.join("\n"))
}

fn client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        // reqwest 传递依赖了 rustls 但不保证唯一确定加密后端，不显式装一个
        // 默认的，第一次真正握手时会直接 panic（服务端那边已经踩过这个坑，
        // 见 server/src/main.rs 的同一行注释）。重复调用不会报错，忽略返回值。
        let _ = rustls::crypto::ring::default_provider().install_default();

        let certs = reqwest::Certificate::from_pem_bundle(pinned_certs_pem().as_bytes())
            .expect("内置证书 PEM 解析失败——多半是粘贴时手滑改坏了");
        assert!(!certs.is_empty(), "没有任何可信证书");

        // 每个请求都带上客户端版本号：服务端低于 MIN_CLIENT 的一律 426（见服务端
        // client_version_gate）。这防不住故意改版本号的人，挡的是正常用着老版本的人。
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            "X-Client-Version",
            reqwest::header::HeaderValue::from_static(env!("CARGO_PKG_VERSION")),
        );

        let mut builder = reqwest::Client::builder()
            .tls_built_in_root_certs(false) // 只信任下面这几张，不信任系统公共信任链
            .default_headers(headers)
            .timeout(std::time::Duration::from_secs(60));
        for cert in certs {
            builder = builder.add_root_certificate(cert);
        }
        builder.build().expect("构建 HTTPS 客户端失败")
    })
}

fn describe_connect_err(e: reqwest::Error) -> String {
    format!("无法连接服务器：{e}")
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AccountView {
    pub activated: bool,
    pub balance: i64,
}

/// 所有需要登录的请求都从这里出去。
///
/// 没有本地 token 就直接返回"请先登录"，不发这一趟网络请求——省一次往返，
/// 也让"未登录"和"服务器连不上"两种情况在 UI 上不会混成同一句话。
fn bearer() -> Result<String, String> {
    session::token().ok_or_else(|| "请先登录。".to_string())
}

/// 统一处理响应。
///
/// 401 在这里集中清掉本地会话，而不是让每个调用点各写一遍——漏掉一处就会
/// 出现"服务器早就不认这个 token 了，客户端还一直拿它去撞"的状态。
async fn parse_json<T: serde::de::DeserializeOwned>(resp: reqwest::Response) -> Result<T, String> {
    let status = resp.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        session::clear();
        let detail = resp.text().await.unwrap_or_default();
        return Err(if detail.is_empty() { "登录已过期，请重新登录。".to_string() } else { detail });
    }
    if !status.is_success() {
        let detail = resp.text().await.unwrap_or_default();
        return Err(if detail.is_empty() { "服务器拒绝了这次请求。".to_string() } else { detail });
    }
    resp.json().await.map_err(|e| format!("解析服务器响应失败：{e}"))
}

async fn get_auth<T: serde::de::DeserializeOwned>(path: &str) -> Result<T, String> {
    let token = bearer()?;
    let resp = client()
        .get(format!("{}{path}", server_base()))
        .bearer_auth(token)
        .send()
        .await
        .map_err(describe_connect_err)?;
    parse_json(resp).await
}

async fn post_auth<T: serde::de::DeserializeOwned>(
    path: &str,
    body: &serde_json::Value,
) -> Result<T, String> {
    let token = bearer()?;
    let resp = client()
        .post(format!("{}{path}", server_base()))
        .bearer_auth(token)
        .json(body)
        .send()
        .await
        .map_err(describe_connect_err)?;
    parse_json(resp).await
}

/// 不需要登录的 POST（注册、登录、找回密码这几个本来就是登录之前的动作）。
async fn post_public<T: serde::de::DeserializeOwned>(
    path: &str,
    body: &serde_json::Value,
) -> Result<T, String> {
    let resp = client()
        .post(format!("{}{path}", server_base()))
        .json(body)
        .send()
        .await
        .map_err(describe_connect_err)?;
    parse_json(resp).await
}

// ---------------------------------------------------------------- 账号
//
// 请求体一律 snake_case、**不加** rename_all；响应体一律 camelCase、加 rename_all。
// 这不是风格洁癖，是和服务端 server/src/auth.rs 对齐的硬约定——两边字段名对不上时，
// 各自的单测都是绿的，只有 tests/remote_integration.rs 那种真实 HTTP 往返才抓得到
// （下面 AiGenerateReq 上那条注释记的就是真踩过的那一次）。

#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct UserView {
    pub username: String,
    pub phone_masked: String,
    pub created_at: u64,
    /// 这个账号是管理员。界面靠它在名字后面缀 `<管理员>`。
    /// 老服务端不发这个字段，所以要 default。
    #[serde(default)]
    pub is_admin: bool,
    /// 收藏的万灯集作品 id。
    #[serde(default)]
    pub favorites: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionView {
    pub token: String,
    pub expires_at: u64,
    pub user: UserView,
    pub balance: i64,
    pub activated: bool,
    #[serde(default)]
    pub admin_verified: bool,
}

#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MeView {
    pub user: UserView,
    pub balance: i64,
    pub activated: bool,
    /// 当前会话有没有通过 ADMIN_TOKEN 验证。管理页入口靠它显示。
    #[serde(default)]
    pub admin_verified: bool,
    /// 管理员手动改余额留下的通知。**服务端读到即清空**，所以这批数据
    /// 只会到达客户端一次——拿到就必须弹出来，丢了就再也没有了。
    #[serde(default)]
    pub notices: Vec<BalanceNotice>,
    /// 贡献者等级。老服务端不发 → 0。
    #[serde(default)]
    pub contributor_level: u8,
}

#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct BalanceNotice {
    /// 正数是加、负数是扣。界面按正负选两套完全不同的文案。
    pub delta: i64,
    pub balance_after: i64,
    pub at: u64,
}

#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CodeSentView {
    pub ok: bool,
    pub phone_masked: String,
    pub expires_in_secs: u32,
    /// 服务端 SMS_KIND=log 时为 true。界面上要提示"当前是日志模式，
    /// 短信不会真的发出"，否则用户会一直等一条永远不会来的短信。
    pub log_mode: bool,
    /// 短信开头方括号里那个签名，由服务端下发。
    /// `#[serde(default)]` 是给老服务端留的：它不发这个字段，反序列化不能因此失败。
    #[serde(default)]
    pub sign_name: Option<String>,
}

#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct VersionView {
    /// 服务端的逃生开关：短信通道整个挂掉时把它设成 false，客户端就不挡登录门禁。
    pub auth_required: bool,
    pub min_client: String,
    /// 短信签名。老服务端不发，所以是可选的。
    #[serde(default)]
    pub sms_sign_name: Option<String>,
    /// AI 连续对话轮数（服务端默认模型）。老服务端不发 → None，界面退回内置的 3。
    #[serde(default)]
    pub max_context_rounds: Option<u32>,
    /// 各模型各自允许的轮数。老服务端不发 → 空表。
    #[serde(default)]
    pub model_context_rounds: std::collections::HashMap<String, u32>,
    /// 测试版「自带 API key」开着没有。老服务端不发 → false。
    #[serde(default)]
    pub byok_enabled: bool,
    /// 最新客户端的内部版本号；空 = 服务端没配，不提示。老服务端不发 → 空。
    #[serde(default)]
    pub latest_client: String,
    /// 最新版给人看的名字，比如 "5.0-rc2"。
    #[serde(default)]
    pub latest_display: String,
    /// 下载页地址。
    #[serde(default)]
    pub download_url: String,
    #[serde(default)]
    pub operations: Option<serde_json::Value>,
}

pub async fn register_begin(username: &str, password: &str, phone: &str) -> Result<CodeSentView, String> {
    post_public(
        "/v1/auth/register/begin",
        &serde_json::json!({ "username": username, "password": password, "phone": phone }),
    )
    .await
}

pub async fn register_resend(phone: &str) -> Result<CodeSentView, String> {
    post_public("/v1/auth/register/resend", &serde_json::json!({ "phone": phone })).await
}

pub async fn register_verify(phone: &str, code: &str) -> Result<SessionView, String> {
    post_public("/v1/auth/register/verify", &serde_json::json!({ "phone": phone, "code": code })).await
}

pub async fn login(account: &str, password: &str) -> Result<SessionView, String> {
    post_public("/v1/auth/login", &serde_json::json!({ "account": account, "password": password })).await
}

pub async fn logout() -> Result<(), String> {
    // 本地会话无论如何都要清掉：就算服务器这次没连上，用户点了"退出登录"
    // 就该在这台机器上退出，不能因为网络问题把人留在登录态。
    let result: Result<serde_json::Value, String> = post_auth("/v1/auth/logout", &serde_json::json!({})).await;
    session::clear();
    result.map(|_| ())
}

pub async fn me() -> Result<MeView, String> {
    get_auth("/v1/auth/me").await
}

pub async fn change_password(old_password: &str, new_password: &str) -> Result<(), String> {
    let _: serde_json::Value = post_auth(
        "/v1/auth/password/change",
        &serde_json::json!({ "old_password": old_password, "new_password": new_password }),
    )
    .await?;
    // 服务端改密会吊销所有会话，本地这份也就作废了
    session::clear();
    Ok(())
}

pub async fn reset_begin(phone: &str) -> Result<CodeSentView, String> {
    post_public("/v1/auth/reset/begin", &serde_json::json!({ "phone": phone })).await
}

pub async fn reset_confirm(phone: &str, code: &str, new_password: &str) -> Result<(), String> {
    let _: serde_json::Value = post_public(
        "/v1/auth/reset/confirm",
        &serde_json::json!({ "phone": phone, "code": code, "new_password": new_password }),
    )
    .await?;
    Ok(())
}

pub async fn change_username(new_username: &str) -> Result<MeView, String> {
    post_auth("/v1/auth/username", &serde_json::json!({ "newUsername": new_username })).await
}

/// 用 ADMIN_TOKEN 把当前会话升级成管理员会话。
///
/// token 只在这一次调用里出现，**不落盘、不缓存**。每次重新登录都要重新输
/// 一遍——这正是服务端把管理权限记在会话上（而不是记在账号上）的用意。
pub async fn admin_unlock(token: &str) -> Result<MeView, String> {
    post_auth("/v1/auth/admin/unlock", &serde_json::json!({ "token": token })).await
}

// ---------------------------------------------------------------- 管理页
//
// 这一整段都只在"当前会话已解锁管理员"时才有意义。没解锁的话服务端一律
// 回 404（不是 403），所以这里的错误信息会是"服务器拒绝了这次请求"，
// 界面上要引导用户回去重新输 token，而不是显示成"功能坏了"。

pub async fn admin_users() -> Result<serde_json::Value, String> {
    get_auth("/v1/admin/session/users").await
}

pub async fn admin_lookup(query: &str) -> Result<serde_json::Value, String> {
    post_auth("/v1/admin/session/lookup", &serde_json::json!({ "query": query })).await
}

pub async fn admin_adjust_balance(query: &str, delta: i64) -> Result<serde_json::Value, String> {
    post_auth("/v1/admin/session/balance", &serde_json::json!({ "query": query, "delta": delta })).await
}

pub async fn admin_delete_user(query: &str, confirm: &str) -> Result<serde_json::Value, String> {
    post_auth(
        "/v1/admin/session/user/delete",
        &serde_json::json!({ "query": query, "confirm": confirm }),
    )
    .await
}

pub async fn admin_get_env() -> Result<serde_json::Value, String> {
    get_auth("/v1/admin/session/env").await
}

pub async fn admin_set_env(
    key: &str,
    value: &str,
    confirm: Option<&str>,
) -> Result<serde_json::Value, String> {
    post_auth(
        "/v1/admin/session/env",
        &serde_json::json!({ "key": key, "value": value, "confirm": confirm }),
    )
    .await
}

pub async fn admin_get_policy() -> Result<serde_json::Value, String> {
    get_auth("/v1/admin/session/policy").await
}

pub async fn admin_set_policy(policy: serde_json::Value) -> Result<serde_json::Value, String> {
    post_auth("/v1/admin/session/policy", &serde_json::json!({ "policy": policy })).await
}

/// 以某人身份登录。返回的 token 由调用方（admin.rs）写进本地会话文件——
/// 换句话说这一步会把当前的管理员会话**顶掉**，回去要重新登录。
pub async fn admin_impersonate(query: &str) -> Result<serde_json::Value, String> {
    post_auth("/v1/admin/session/impersonate", &serde_json::json!({ "query": query })).await
}

pub async fn admin_health() -> Result<serde_json::Value, String> {
    get_auth("/v1/admin/session/health").await
}

pub async fn admin_restart() -> Result<serde_json::Value, String> {
    post_auth("/v1/admin/session/restart", &serde_json::json!({})).await
}

// ---------------------------------------------------------------- 万灯集
//
// 返回类型统一用 serde_json::Value 而不是各定义一个结构体。
//
// 【为什么这里可以，账号那边不行】账号那边字段对不上会静默出错（比如
// balance 读不到就默认 0，用户看到余额清零），所以必须用强类型 + 集成测试
// 兜住。万灯集这边客户端只是**原样转发给前端渲染**，一个字段都不参与计算，
// 中间加一层 Rust 结构体只会变成"每加一个字段要在三个地方各写一遍"。

/// 匿名也能看的 GET。广场不要求登录——没登录时不带 Authorization 头，
/// 服务端据此把 liked/favorited 都算成 false。
async fn get_maybe_auth<T: serde::de::DeserializeOwned>(path: &str) -> Result<T, String> {
    let mut req = client().get(format!("{}{path}", server_base()));
    if let Some(t) = session::token() {
        req = req.bearer_auth(t);
    }
    let resp = req.send().await.map_err(describe_connect_err)?;
    parse_json(resp).await
}

pub async fn plaza_categories() -> Result<serde_json::Value, String> {
    get_maybe_auth("/v1/plaza/categories").await
}

pub async fn plaza_list(query: &str) -> Result<serde_json::Value, String> {
    let path = if query.is_empty() {
        "/v1/plaza/works".to_string()
    } else {
        format!("/v1/plaza/works?{query}")
    };
    get_maybe_auth(&path).await
}

pub async fn plaza_get(id: &str) -> Result<serde_json::Value, String> {
    get_maybe_auth(&format!("/v1/plaza/works/{id}")).await
}

pub async fn plaza_publish(body: serde_json::Value) -> Result<serde_json::Value, String> {
    post_auth("/v1/plaza/works", &body).await
}

pub async fn plaza_delete(id: &str) -> Result<serde_json::Value, String> {
    let token = bearer()?;
    let resp = client()
        .delete(format!("{}/v1/plaza/works/{id}", server_base()))
        .bearer_auth(token)
        .send()
        .await
        .map_err(describe_connect_err)?;
    parse_json(resp).await
}

pub async fn plaza_like(id: &str) -> Result<serde_json::Value, String> {
    post_auth(&format!("/v1/plaza/works/{id}/like"), &serde_json::json!({})).await
}

pub async fn plaza_favorite(id: &str) -> Result<serde_json::Value, String> {
    post_auth(&format!("/v1/plaza/works/{id}/favorite"), &serde_json::json!({})).await
}

/// 记一次下载。失败不该挡住用户真正的动作（内容详情里已经拿到了），
/// 所以调用方通常忽略它的错误。
///
/// 登录了就带上凭据：服务端现在**只给登录用户计数、每人每作品只算一次**
/// （防刷）。不带的话服务端照样返回 200，但这次下载不会被计进去。
pub async fn plaza_download(id: &str) -> Result<serde_json::Value, String> {
    let mut req = client().post(format!("{}/v1/plaza/works/{id}/download", server_base()));
    if let Some(t) = session::token() {
        req = req.bearer_auth(t);
    }
    let resp = req.send().await.map_err(describe_connect_err)?;
    parse_json(resp).await
}

pub async fn plaza_comment(id: &str, body: &str) -> Result<serde_json::Value, String> {
    post_auth(&format!("/v1/plaza/works/{id}/comments"), &serde_json::json!({ "body": body })).await
}

pub async fn plaza_report(id: &str, comment_id: Option<&str>, reason: &str) -> Result<serde_json::Value, String> {
    let path = match comment_id {
        Some(cid) => format!("/v1/plaza/works/{id}/comments/{cid}/report"),
        None => format!("/v1/plaza/works/{id}/report"),
    };
    post_auth(&path, &serde_json::json!({ "reason": reason })).await
}

// ---------------------------------------------------------------- 管理：审核 / 敏感词 / 贡献数据

pub async fn admin_reports() -> Result<serde_json::Value, String> {
    get_auth("/v1/admin/session/reports").await
}

pub async fn admin_resolve_report(work_id: &str, comment_id: Option<&str>, action: &str) -> Result<serde_json::Value, String> {
    post_auth(
        "/v1/admin/session/reports/resolve",
        &serde_json::json!({ "workId": work_id, "commentId": comment_id, "action": action }),
    )
    .await
}

pub async fn admin_get_words() -> Result<serde_json::Value, String> {
    get_auth("/v1/admin/session/words").await
}

pub async fn admin_set_words(text: &str) -> Result<serde_json::Value, String> {
    post_auth("/v1/admin/session/words", &serde_json::json!({ "text": text })).await
}

pub async fn admin_telemetry(kind: &str, user: &str, limit: u32) -> Result<serde_json::Value, String> {
    let token = bearer()?;
    let resp = client()
        .get(format!("{}/v1/admin/session/telemetry", server_base()))
        .query(&[("kind", kind), ("user", user), ("limit", &limit.to_string())])
        .bearer_auth(token)
        .send()
        .await
        .map_err(describe_connect_err)?;
    parse_json(resp).await
}

// ---------------------------------------------------------------- 贡献者计划

#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ContributorView {
    pub level: u8,
    /// 余额变化：正数是奖励，负数是收回。dryRun 时是"假如执行"的数。
    pub delta: i64,
    pub balance: i64,
    pub applied: bool,
}

pub async fn contributor_set(level: u8, dry_run: bool) -> Result<ContributorView, String> {
    post_auth("/v1/contributor", &serde_json::json!({ "level": level, "dryRun": dry_run })).await
}

pub async fn telemetry_upload(kind: &str, data: &serde_json::Value) -> Result<serde_json::Value, String> {
    post_auth("/v1/telemetry", &serde_json::json!({ "kind": kind, "data": data })).await
}

pub async fn plaza_delete_comment(id: &str, comment_id: &str) -> Result<serde_json::Value, String> {
    let token = bearer()?;
    let resp = client()
        .delete(format!("{}/v1/plaza/works/{id}/comments/{comment_id}", server_base()))
        .bearer_auth(token)
        .send()
        .await
        .map_err(describe_connect_err)?;
    parse_json(resp).await
}

pub async fn server_version() -> Result<VersionView, String> {
    let resp = client()
        .get(format!("{}/v1/version", server_base()))
        .send()
        .await
        .map_err(describe_connect_err)?;
    parse_json(resp).await
}

// ---------------------------------------------------------------- 账本

pub async fn balance() -> Result<AccountView, String> {
    get_auth("/v1/balance").await
}

pub async fn redeem_afdian_order(order_number: &str) -> Result<AccountView, String> {
    post_auth(
        "/v1/topup/afdian/redeem",
        &serde_json::json!({ "order_number": order_number }),
    ).await
}

pub async fn activate(license_key: &str) -> Result<AccountView, String> {
    post_auth("/v1/activate", &serde_json::json!({ "license_key": license_key })).await
}

pub async fn topup(coins: i64) -> Result<AccountView, String> {
    post_auth("/v1/topup", &serde_json::json!({ "coins": coins })).await
}

#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TopupTier {
    pub yuan: f64,
    pub coins: i64,
}

/// 充值档位改成从服务器拉：以前客户端和服务端各维护一份静态表，改一边忘另一边
/// 就会出现"界面上写着 5 元 5100 币、点下去服务器说这不是预设档位"。
pub async fn topup_tiers() -> Result<Vec<TopupTier>, String> {
    let resp = client()
        .get(format!("{}/v1/topup/tiers", server_base()))
        .send()
        .await
        .map_err(describe_connect_err)?;
    parse_json(resp).await
}

// 注意：不能加 #[serde(rename_all = "camelCase")]——服务器那边
// （server/src/main.rs 的 AiGenerateReq）用的是原样 snake_case 字段名，
// 没有做驼峰转换。两边字段名对不上，服务器会直接报"缺字段"（真的踩过一次，
// 靠 tests/remote_integration.rs 的真实 HTTP 往返测试才抓出来——如果只是
// 各自测各自的序列化/反序列化，两边"看起来都对"，问题只在两者对接的地方）。
#[derive(Serialize)]
struct AiGenerateReq<'a> {
    user_text: &'a str,
    history: &'a [ChatTurn],
    /// 留空/不传时服务器退回 .env 里 AI_MODEL 配置的默认值（见
    /// server/src/main.rs::ai_generate）。endpoint/key 依然只由服务器决定，
    /// 不接受客户端指定——那两个是真正的凭证，模型名只是"选哪档价格/能力"
    /// 的偏好，交给用户选没有安全问题。
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<&'a str>,
    /// 目标 Minecraft 版本字符串（如 "java_1_21_11_plus"/"bedrock"），原样
    /// 透传给服务器——`give::dispatch`/`give::builder` 现在跑在服务器上，
    /// 版本感知的目录校验/指令构建都需要这个信息（见迁移计划）。这里不用
    /// 客户端自己的 GiveVersion 类型，直接收一个前端已经算好的字符串即可，
    /// 客户端 Rust 侧不需要再理解这个枚举的具体取值。
    version: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiGenerateResp {
    pub ok: bool,
    pub commands: Vec<String>,
    pub loop_commands: Vec<String>,
    pub failures: Vec<String>,
    pub explanation: String,
    pub error: Option<String>,
    pub usage: Option<AiUsage>,
    /// 供客户端存入多轮对话历史使用，不在 UI 展示。
    pub raw_content: Option<String>,
    pub balance: i64,
}

pub async fn ai_generate(
    user_text: &str,
    model: Option<&str>,
    version: &str,
    history: &[ChatTurn],
) -> Result<AiGenerateResp, String> {
    let token = bearer()?;
    let resp = client()
        .post(format!("{}/v1/ai/generate", server_base()))
        .bearer_auth(token)
        .json(&AiGenerateReq { user_text, history, model, version })
        .send()
        .await
        .map_err(describe_connect_err)?;
    parse_json(resp).await
}

// ---------------------------------------------------------------- 测试版：自带 API key

#[derive(Serialize)]
struct ByokBuildReq<'a> {
    content: &'a str,
    version: &'a str,
    /// 只用于高级贡献者的 AI 记录（服务端决定记不记），不影响构建。
    user_text: &'a str,
    model: &'a str,
}

/// 把用户自己的 key 调出来的 AI 输出交给服务端构建器转成指令。不扣费。
/// 返回的形状和 `ai_generate` 完全一样（服务端两条路共用同一个构建函数）。
pub async fn byok_build(content: &str, version: &str, user_text: &str, model: &str) -> Result<AiGenerateResp, String> {
    let token = bearer()?;
    let resp = client()
        .post(format!("{}/v1/byok/build", server_base()))
        .bearer_auth(token)
        .json(&ByokBuildReq { content, version, user_text, model })
        .send()
        .await
        .map_err(describe_connect_err)?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Err("服务端已关闭「使用自己的 API key」功能。".to_string());
    }
    parse_json(resp).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_ai_request_contains_no_system_prompt() {
        let history = vec![ChatTurn { role: "user".into(), content: "上一轮".into() }];
        let body = serde_json::to_value(AiGenerateReq {
            user_text: "给我一把剑", history: &history,
            model: Some("qwen3.8-flash"), version: "java_26_3_plus",
        }).unwrap();
        assert_eq!(body, serde_json::json!({
            "user_text": "给我一把剑", "history": [{"role":"user","content":"上一轮"}],
            "model": "qwen3.8-flash", "version": "java_26_3_plus",
        }));
    }

    /// 防的是"占位符忘了换成真实证书"或者"贴的时候手滑改坏了"这两种情况——
    /// 光靠人眼看 PEM 那一长串 base64 是看不出来对不对的，跑这条测试
    /// 至少能保证每一张都是能被 reqwest 正常解析的合法证书。
    #[test]
    fn pinned_certs_are_valid_parseable_certificates() {
        for (i, pem) in PINNED_CERT_PEMS.iter().enumerate() {
            reqwest::Certificate::from_pem(pem.as_bytes())
                .unwrap_or_else(|e| panic!("第 {i} 张锁定证书解析失败，是不是粘贴时手滑改坏了：{e}"));
        }
        // 拼接后整包解析必须拿到同样多张——client() 走的是这条路径
        let bundle = reqwest::Certificate::from_pem_bundle(PINNED_CERT_PEMS.join("\n").as_bytes()).unwrap();
        assert_eq!(bundle.len(), PINNED_CERT_PEMS.len());
    }

    /// 证书内容长度做个粗筛：早前的占位符字符串远比一份真实证书短。
    /// SERVER_BASE 打的地址和证书 SAN 是否匹配这件事，靠的是
    /// tests/remote_integration.rs 那条真实 TLS 握手的集成测试来验证。
    #[test]
    fn pinned_certs_are_not_placeholders_and_distinct() {
        for pem in PINNED_CERT_PEMS {
            assert!(pem.len() > 200, "证书内容看起来太短，多半还是占位符没换成真实证书");
            assert!(!pem.contains("REPLACE_WITH_REAL"), "还是占位符文本，没有换成真实证书内容");
        }
        assert_ne!(PRIMARY_CERT_PEM, BACKUP_CERT_PEM, "备用证书和主证书是同一张，等于没备");
    }
}
