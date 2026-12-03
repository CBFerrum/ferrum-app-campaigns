//! Handing marketing emails to the Mail app: the hourly sending budget of campaigns and journeys,
//! the personalized message (template, tracked links, open pixel, preheader, signed
//! unsubscribe link and footer, a plain-text part) and the `Communication` record the Mail app
//! delivers after commit — with its retries, account selection and threading.

use crate::render::{self, add_preheader, append_to_body, footer, pixel, rewrite_links};
use crate::util::{self, simple, values};
use chrono::{DateTime, Utc};
use ferrum_kernel::capability::Invocation;
use ferrum_kernel::retention::Purpose;
use ferrum_kernel::{Ctx, Error, Kernel, Result, Tx};
use regex::Regex;
use serde_json::{Map, Value, json};
use sqlx::{Postgres, QueryBuilder};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use uuid::Uuid;

/// Advisory lock class serializing a tenant's sending budget (with the tenant as the key).
const BUDGET_LOCK: i32 = 0x4341_4D50;

/// Serializes budget checks of a tenant until the transaction ends, so concurrent workers
/// never spend the same hour's room twice.
pub async fn lock_budget(tx: &mut Tx, tenant: Uuid) -> Result<()> {
    sqlx::query("select pg_advisory_xact_lock($1, hashtext($2::text))").bind(BUDGET_LOCK).bind(tenant).execute(&mut **tx).await?;
    Ok(())
}

/// The workspace's hourly limit (Campaign Settings) for campaigns and journeys together.
pub async fn hourly_limit(tx: &mut Tx, tenant: Uuid) -> Result<i64> {
    let limit: Option<Option<i64>> =
        sqlx::query_scalar("select hourly_limit from e_campaign_settings where tenant_id = $1 limit 1").bind(tenant).fetch_optional(&mut **tx).await?;
    Ok(limit.flatten().unwrap_or(500).max(1))
}

/// Emails the tenant may still hand over this hour: the hourly limit minus what campaigns and
/// journeys sent in the last hour.
pub async fn hourly_room(tx: &mut Tx, tenant: Uuid) -> Result<i64> {
    let limit = hourly_limit(tx, tenant).await?;
    let used: i64 = sqlx::query_scalar(
        "select count(*) from e_campaign_recipient where tenant_id = $1 and communication is not null and queued_at > now() - interval '1 hour'",
    )
    .bind(tenant)
    .fetch_one(&mut **tx)
    .await?;
    Ok((limit - used).max(0))
}

/// The frequency cap as `(emails, days)`, when the workspace set one (Campaign Settings; none or 0 = no cap).
pub async fn frequency(tx: &mut Tx, tenant: Uuid) -> Result<Option<(i64, i64)>> {
    let row: Option<(Option<i64>, Option<i64>)> = sqlx::query_as("select frequency_cap, frequency_days from e_campaign_settings where tenant_id = $1 limit 1")
        .bind(tenant)
        .fetch_optional(&mut **tx)
        .await?;
    Ok(row.and_then(|(cap, days)| {
        let cap = cap.unwrap_or(0);
        (cap > 0).then(|| (cap, days.unwrap_or(7).max(1)))
    }))
}

/// The promotional emails handed to contact `c` within `days`: rows with a `communication` (what Mail was given), on
/// email, of no topic or one that is not operational. Rows claimed in the running batch have no `communication` yet.
pub fn push_recent(qb: &mut QueryBuilder<Postgres>, days: i64) {
    qb.push(
        "(select count(*) from e_campaign_recipient r left join e_marketing_topic tp on tp.tenant_id = r.tenant_id and tp.id = r.topic          where r.tenant_id = c.tenant_id and r.contact = c.id and r.communication is not null and r.queued_at > now() - make_interval(days => ",
    )
    .push_bind(days as i32)
    .push(") and coalesce(r.channel, 'Email') = 'Email' and coalesce(tp.category, '') <> 'Operational')");
}

/// Of `contacts`, who already has `cap` promotional emails within `days`. Call it after `lock_budget`: a second sender
/// then waits for the first one's commit and sees its rows.
pub async fn capped(tx: &mut Tx, tenant: Uuid, contacts: &[Uuid], cap: i64, days: i64) -> Result<HashSet<Uuid>> {
    let mut qb: QueryBuilder<Postgres> = QueryBuilder::new("select c.id from e_marketing_contact c where c.tenant_id = ");
    qb.push_bind(tenant).push(" and c.id = any(").push_bind(contacts.to_vec()).push(") and ");
    push_recent(&mut qb, days);
    qb.push(" >= ").push_bind(cap);
    Ok(qb.build_query_scalar::<Uuid>().fetch_all(&mut **tx).await?.into_iter().collect())
}

/// When `contact` is at the cap, the time of the oldest counted email (the cap frees when it leaves the window).
pub async fn cap_since(tx: &mut Tx, tenant: Uuid, contact: Uuid, cap: i64, days: i64) -> Result<Option<DateTime<Utc>>> {
    let at: Option<Option<DateTime<Utc>>> = sqlx::query_scalar(
        "select min(r.queued_at) from e_campaign_recipient r left join e_marketing_topic tp on tp.tenant_id = r.tenant_id and tp.id = r.topic \
         where r.tenant_id = $1 and r.contact = $2 and r.communication is not null and r.queued_at > now() - make_interval(days => $3) \
         and coalesce(r.channel, 'Email') = 'Email' and coalesce(tp.category, '') <> 'Operational' having count(*) >= $4",
    )
    .bind(tenant)
    .bind(contact)
    .bind(days as i32)
    .bind(cap)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(at.flatten())
}

/// An email before personalization.
#[derive(Debug, Clone)]
pub struct Draft {
    pub subject: String,
    pub preheader: Option<String>,
    pub html: String,
    pub text: Option<String>,
}

/// How an email's links are made.
#[derive(Debug, Clone)]
pub struct Links {
    /// Absolute root of the public endpoints.
    pub base: String,
    pub key: Vec<u8>,
    pub track_opens: bool,
    /// URL → link number of the tracked links (`None`: clicks are not tracked).
    pub tracked: Option<HashMap<String, i32>>,
    pub postal_address: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Composed {
    pub subject: String,
    pub html: String,
    pub text: String,
    /// The recipient's signed unsubscribe link; `None` for mail that is not marketing (a confirmation asks for no opt-out).
    pub unsubscribe: Option<String>,
}

/// The `headers` of a marketing Communication: List-Unsubscribe (RFC 2369) with the recipient's own link, and the
/// one-click form of it (RFC 8058) so mail clients unsubscribe with one POST.
pub fn unsubscribe_headers(url: &str) -> Value {
    json!({"List-Unsubscribe": format!("<{url}>"), "List-Unsubscribe-Post": "List-Unsubscribe=One-Click"})
}

pub fn open_url(l: &Links, recipient: Uuid) -> String {
    format!("{}/o/{}.{}.gif", l.base, simple(recipient), util::sign(&l.key, &format!("open:{recipient}")))
}

pub fn click_url(l: &Links, recipient: Uuid, link: i32) -> String {
    format!("{}/c/{}.{link}.{}", l.base, simple(recipient), util::sign(&l.key, &format!("click:{recipient}:{link}")))
}

pub fn unsubscribe_url(l: &Links, recipient: Uuid) -> String {
    format!("{}/u/{}.{}", l.base, simple(recipient), util::sign(&l.key, &format!("unsubscribe:{recipient}")))
}

static ANCHOR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)<a\b[^>]*?\bhref\s*=\s*(?:"([^"]*)"|'([^']*)')[^>]*>(.*?)</a\s*>"#).expect("anchor pattern"));

/// The plain-text version of an HTML email: link targets stay readable (and tracked).
pub fn html_text(html: &str) -> String {
    let with_urls = ANCHOR.replace_all(html, |c: &regex::Captures<'_>| {
        let url = render::html_unescape(c.get(1).or(c.get(2)).map(|m| m.as_str()).unwrap_or_default().trim());
        let label = &c[3];
        if url.is_empty() || url.starts_with('#') { label.to_string() } else { format!("{label} ({})", util::html_escape(&url)) }
    });
    mail_parser::decoders::html::html_to_text(&with_urls).trim().to_string()
}

/// Personalizes `d` for one recipient: the template context has `contact` (also as `doc`, the
/// Mail app's name for it), `unsubscribe_url` and `extra`. Content without its own unsubscribe
/// link gets the footer; static links become tracked click links; the pixel goes last.
pub fn compose(d: &Draft, contact: &Value, extra: &Map<String, Value>, recipient: Uuid, l: &Links) -> Result<Composed> {
    let unsubscribe = unsubscribe_url(l, recipient);
    let mut ctx = Map::new();
    ctx.insert("contact".into(), contact.clone());
    ctx.insert("doc".into(), contact.clone());
    ctx.insert("unsubscribe_url".into(), json!(unsubscribe));
    for (k, v) in extra {
        ctx.insert(k.clone(), v.clone());
    }
    let ctx = Value::Object(ctx);
    let subject = render::render_line(&d.subject, &ctx)?;
    let mut html = render::render_html(&d.html, &ctx)?;
    if !d.html.contains("unsubscribe_url") {
        html = append_to_body(&html, &footer(&unsubscribe, l.postal_address.as_deref()));
    }
    if let Some(map) = &l.tracked {
        html = rewrite_links(&html, |u| map.get(u).map(|n| click_url(l, recipient, *n)));
    }
    let mut text = match &d.text {
        Some(t) => render::render_text(t, &ctx)?,
        None => html_text(&html),
    };
    if !text.contains(&unsubscribe) {
        text.push_str(&format!("\n\n--\nUnsubscribe: {unsubscribe}\n"));
    }
    if let Some(p) = &d.preheader {
        let p = render::render_line(p, &ctx)?;
        if !p.is_empty() {
            html = add_preheader(&html, &p);
        }
    }
    if l.track_opens {
        html = append_to_body(&html, &pixel(&open_url(l, recipient)));
    }
    if subject.is_empty() {
        return Err(Error::invalid("the subject renders empty"));
    }
    Ok(Composed { subject, html, text, unsubscribe: Some(unsubscribe) })
}

/// Queues the email as an outgoing `Communication` on the contact's timeline, in the caller's
/// transaction: the Mail app sends it after commit (never if the transaction rolls back).
/// Queues an email with the Mail app. `marketing`: a campaign's or a journey's, which the Mail app sends
/// only to someone who has not withdrawn their consent to marketing, asked as it goes (FEO-015); a
/// confirmation they asked for, or a test send, is transactional.
/// What a queued email is: mail to a list (with its unsubscribe headers), sent as marketing or, for an operational
/// topic, as a notice; or one the person asked for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Bulk(Purpose),
    Transactional,
}

/// Mail's operation that makes a mail (declared in the package's `uses`).
pub(crate) const MAIL_CREATE: &str = "comms.communication.create";
/// Mail's answers about a sending account (declared in the package's `uses`).
const ACCOUNT_SENDER: &str = "comms.email_account.sender";
const ACCOUNT_LIST: &str = "comms.email_account.list";

/// Makes the email through Mail's operation, in the caller's transaction (Mail sends it after commit, never if the
/// transaction rolls back), under `key`: a repeat of the same key answers the first mail's id.
#[allow(clippy::too_many_arguments)]
pub async fn queue(
    k: &Kernel,
    ctx: &Ctx,
    tx: &mut Tx,
    account: Option<Uuid>,
    to: &str,
    c: &Composed,
    reference: (&str, Uuid),
    kind: Kind,
    key: &str,
) -> Result<Uuid> {
    let marketing = kind == Kind::Bulk(Purpose::Marketing);
    let mut doc = values([
        ("channel", json!("Email")),
        ("direction", json!("Sent")),
        ("email_account", json!(account.map(|a| a.to_string()))),
        ("recipients", json!(to)),
        ("subject", json!(util::cut(&c.subject, 998))),
        ("content", json!(c.html)),
        ("text_content", json!(c.text)),
        ("reference_entity", json!(reference.0)),
        ("reference_id", json!(reference.1.to_string())),
        ("purpose", json!(if marketing { "Marketing" } else { "Transactional" })),
        ("seen", json!(true)),
    ]);
    if let (Kind::Bulk(_), Some(url)) = (kind, &c.unsubscribe) {
        doc.insert("headers".into(), unsubscribe_headers(url));
    }
    let ask = Invocation::new(MAIL_CREATE, json!({"values": doc})).key(key.to_string());
    let answer = k.call_tx(&crate::keys::handle(k)?, &util::sys(ctx), tx, &ask).await?;
    let made = answer.result.get("id").or_else(|| answer.result.get("record").and_then(|r| r.get("id")));
    made.and_then(Value::as_str).and_then(|i| i.parse().ok()).ok_or_else(|| Error::internal("Mail made a mail without an id"))
}

/// The account Mail would send from, as Mail describes it.
#[derive(Debug, Clone)]
pub struct Sender {
    pub account: Uuid,
    pub address: String,
    pub can_send: bool,
    pub why_not: Option<String>,
}

/// The sending account of a campaign or journey (its own, else the workspace's default outgoing one), asked of Mail:
/// none when the workspace has no account. Never reads Mail's tables.
pub async fn sender(k: &Kernel, ctx: &Ctx, tx: &mut Tx, account: Option<Uuid>) -> Result<Option<Sender>> {
    let sys = util::sys(ctx);
    let handle = crate::keys::handle(k)?;
    let account = match account {
        Some(a) => a,
        None => {
            let list = Invocation::new(
                ACCOUNT_LIST,
                json!({"filter": {"enable_outgoing": true, "default_outgoing": true, "company": null}, "sort": "created_at asc", "limit": 1}),
            );
            let answer = k.call_tx(&handle, &sys, tx, &list).await?;
            let rows = answer.result.get("rows").or_else(|| answer.result.get("records")).unwrap_or(&answer.result);
            let first = rows.as_array().and_then(|r| r.first()).and_then(|r| r.get("id")).and_then(Value::as_str).and_then(|i| i.parse().ok());
            match first {
                Some(a) => a,
                None => return Ok(None),
            }
        }
    };
    let ask = Invocation::new(ACCOUNT_SENDER, json!({"id": account.to_string()}));
    let answer = match k.call_tx(&handle, &sys, tx, &ask).await {
        Ok(a) => a.result,
        Err(Error::NotFound(_)) => return Err(Error::field("email_account", "does not exist")),
        Err(e) => return Err(e),
    };
    Ok(Some(Sender {
        account,
        address: answer.get("address").and_then(Value::as_str).unwrap_or_default().to_string(),
        can_send: answer.get("can_send").and_then(Value::as_bool).unwrap_or(false),
        why_not: answer.get("why_not").and_then(Value::as_str).map(str::to_string),
    }))
}

/// Numbers the static links of `sources` for `owner` (a campaign or journey), keeping the
/// numbers links already have.
pub async fn register_links(tx: &mut Tx, tenant: Uuid, owner: Uuid, sources: &[&str]) -> Result<()> {
    let mut urls: Vec<String> = Vec::new();
    for src in sources {
        for u in render::static_links(src) {
            if !urls.contains(&u) && urls.len() < render::MAX_LINKS {
                urls.push(u);
            }
        }
    }
    for url in urls {
        sqlx::query(
            "insert into campaigns_link (tenant_id, owner_id, link_no, url) \
             select $1, $2, coalesce(max(link_no), 0) + 1, $3 from campaigns_link where tenant_id = $1 and owner_id = $2 on conflict do nothing",
        )
        .bind(tenant)
        .bind(owner)
        .bind(&url)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

/// The tracked links of a campaign or journey: URL → number.
pub async fn links_of(tx: &mut Tx, tenant: Uuid, owner: Uuid) -> Result<HashMap<String, i32>> {
    let rows: Vec<(String, i32)> =
        sqlx::query_as("select url, link_no from campaigns_link where tenant_id = $1 and owner_id = $2").bind(tenant).bind(owner).fetch_all(&mut **tx).await?;
    Ok(rows.into_iter().collect())
}

/// Everything links need, for a campaign or journey sending now. Fails until the Mail app's
/// Public URL is set (links must reach this server from the internet).
pub async fn links_for(k: &Kernel, tenant: Uuid, owner: Uuid, track_opens: bool, track_clicks: bool) -> Result<Links> {
    let key = util::signing_key(k, tenant).await?;
    let mut tx = k.db.tenant_tx(tenant).await?;
    let base = util::site_base(&mut tx, tenant).await?.ok_or_else(public_url_missing)?;
    let postal_address = util::settings(&mut tx, tenant).await?.postal_address;
    let tracked = if track_clicks { Some(links_of(&mut tx, tenant, owner).await?) } else { None };
    tx.commit().await?;
    Ok(Links { base, key, track_opens, tracked, postal_address })
}

pub fn public_url_missing() -> Error {
    Error::invalid("set the Public URL in Communication Settings (Mail app) first: tracking and unsubscribe links must reach this server")
}

/// Whether the workspace can send: the account (or the default outgoing one, or the server's own mailer) is able to,
/// as Mail says.
pub async fn check_account(k: &Kernel, ctx: &Ctx, tx: &mut Tx, account: Option<Uuid>) -> Result<()> {
    match sender(k, ctx, tx, account).await? {
        Some(s) if s.can_send => Ok(()),
        Some(s) => Err(Error::field("email_account", s.why_not.unwrap_or_else(|| "does not send mail".into()))),
        None if k.mailer.is_some() => Ok(()),
        None => Err(Error::field("email_account", "set up an outgoing email account in the Mail app first (or choose one)")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn links(track: bool) -> Links {
        Links {
            base: "https://erp.test/api/site/acme/campaigns".into(),
            key: b"0123456789abcdef0123456789abcdef".to_vec(),
            track_opens: track,
            tracked: track.then(|| HashMap::from([("https://shop.test/sale".to_string(), 1)])),
            postal_address: Some("Acme Ltd, 1 Main St".into()),
        }
    }

    #[test]
    fn composes_a_personal_tracked_email() {
        let d = Draft {
            subject: "Hi {{ contact.first_name }}".into(),
            preheader: Some("Only for {{ contact.attributes.city }}".into()),
            html: "<html><body><p>Dear {{ doc.first_name }}</p><a href=\"https://shop.test/sale\">Shop</a><a href=\"{{ contact.attributes.url }}\">Mine</a></body></html>".into(),
            text: None,
        };
        let r = Uuid::now_v7();
        let contact = json!({"first_name": "Asha", "attributes": {"city": "Pune", "url": "https://shop.test/sale"}});
        let c = compose(&d, &contact, &Map::new(), r, &links(true)).unwrap();
        assert_eq!(c.subject, "Hi Asha");
        let l = links(true);
        assert!(c.html.contains(&util::html_escape(&click_url(&l, r, 1))), "{}", c.html);
        assert_eq!(c.html.matches("/c/").count(), 2, "the dynamic link renders to a tracked URL too: tracking matches rendered URLs");
        assert!(c.html.contains(&util::html_escape(&unsubscribe_url(&l, r))) && c.html.contains("Acme Ltd, 1 Main St"), "footer");
        assert!(c.html.contains("Only for Pune") && c.html.contains(&open_url(&l, r)));
        assert!(c.html.find("Only for Pune").unwrap() < c.html.find("Dear Asha").unwrap(), "preheader first");
        assert!(c.text.contains("Dear Asha") && c.text.contains(&unsubscribe_url(&l, r)), "{}", c.text);
        assert!(c.text.contains("Shop (https://erp.test/api/site/acme/campaigns/c/"), "{}", c.text);
        // Without tracking: original links, no pixel, still the unsubscribe link.
        let plain = compose(&d, &contact, &Map::new(), r, &links(false)).unwrap();
        assert!(plain.html.contains("href=\"https://shop.test/sale\"") && !plain.html.contains("/o/") && plain.html.contains("/u/"));
        // Content with its own unsubscribe link gets no footer.
        let own = Draft { html: "<p><a href=\"{{ unsubscribe_url }}\">Leave</a></p>".into(), preheader: None, ..d.clone() };
        let c = compose(&own, &contact, &Map::new(), r, &links(false)).unwrap();
        assert!(!c.html.contains("Acme Ltd") && c.html.contains(&util::html_escape(&unsubscribe_url(&l, r))));
        assert!(compose(&Draft { subject: "{{ contact.nope }}".into(), ..own }, &contact, &Map::new(), r, &links(false)).is_err(), "empty subject");
    }
}
