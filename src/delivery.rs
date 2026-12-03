//! Delivery outcomes: the Mail app's verdict on each queued email, and bounces and complaints
//! reported by the mail provider (bounce webhook) or by the receiving server at hand-over.
//!
//! Hard bounces and complaints suppress the address at once; soft bounces count up on the
//! contact (an open or click resets the count) and suppress it at the workspace's limit.
//! Consent changes go through the kernel, so the contact's hook records them and applies the
//! suppression list, the email groups and the linked record.

use crate::contact;
use crate::util::{self, values};
use async_trait::async_trait;
use ferrum_kernel::outbox::{self, Event};
use ferrum_kernel::{Ctx, Doc, DocHook, Error, EventSink, HookCtx, Kernel, Result, Tx};
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Hard,
    Soft,
    Complaint,
}

impl Kind {
    pub fn parse(kind: &str, bounce_type: Option<&str>) -> Option<Kind> {
        match kind.trim().to_ascii_lowercase().as_str() {
            "hard" | "hard_bounce" | "permanent" => Some(Kind::Hard),
            "soft" | "soft_bounce" | "transient" => Some(Kind::Soft),
            "complaint" | "spam" | "abuse" | "spamreport" => Some(Kind::Complaint),
            "bounce" | "bounced" => match bounce_type.map(|t| t.trim().to_ascii_lowercase()) {
                Some(t) if t == "soft" || t == "transient" => Some(Kind::Soft),
                _ => Some(Kind::Hard),
            },
            _ => None,
        }
    }
}

/// Whether a rejection at hand-over says the mailbox does not exist (RFC 3463 5.1.x): the
/// receiving server's own hard bounce.
pub fn mailbox_unknown(error: &str) -> bool {
    let e = error.to_ascii_lowercase();
    ["5.1.1", "5.1.10", "5.1.0"].iter().any(|code| e.contains(code)) || (e.contains("550") && (e.contains("no such user") || e.contains("user unknown")))
}

/// Emails deleted before they were sent fail after a day. What became of every other queued email arrives as Mail's
/// event (`MailSettled`), never by reading Mail's records.
pub async fn sync(k: &Kernel, sys: &Ctx) -> Result<usize> {
    let tenant = sys.tenant;
    let mut tx = k.db.tenant_tx(tenant).await?;
    let gone = sqlx::query(
        "update e_campaign_recipient set status = 'Failed', error = 'the email was deleted before it was sent', version = version + 1, updated_at = now() \
         where tenant_id = $1 and status = 'Queued' and communication is null and message_send is null and queued_at < now() - interval '1 day'",
    )
    .bind(tenant)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    Ok(gone as usize)
}

/// Mail's event that an outgoing email settled (`comms.mail_settled`: sent, failed or withheld): the recipient whose
/// email it was moves once, and a hand-over rejected for an unknown mailbox is a hard bounce.
pub struct MailSettled;

#[async_trait]
impl EventSink for MailSettled {
    async fn on_event(&self, k: &Kernel, ev: &Event) -> Result<()> {
        if ev.topic != "comms.mail_settled" {
            return Ok(());
        }
        let schema = k.registry.schema(ev.tenant_id).await?;
        if !schema.packages.iter().any(|p| p == util::PACKAGE) {
            return Ok(());
        }
        settle(k, &Ctx::system(ev.tenant_id, schema), ev.id, &ev.payload).await
    }
}

/// One `comms.mail_settled` event's share: the recipient whose email it was moves once (the event's id is claimed in the
/// same transaction). Public for the test that delivers the event again.
pub async fn settle(k: &Kernel, sys: &Ctx, event: i64, p: &Value) -> Result<()> {
    let tenant = sys.tenant;
    let (Some(communication), Some(status)) =
        (p.get("communication").and_then(Value::as_str).and_then(|c| c.parse::<Uuid>().ok()), p.get("status").and_then(Value::as_str))
    else {
        return Ok(());
    };
    let text = |f: &str| p.get(f).and_then(Value::as_str).map(str::to_string);
    let (error, message_id) = (text("error").map(|e| util::cut(&e, 500)), text("message_id").map(|m| m.trim().trim_matches(['<', '>']).to_string()));
    let mut tx = k.db.tenant_tx(tenant).await?;
    if !outbox::first_time(&mut tx, tenant, "campaigns.mail_settled", event).await? {
        return Ok(());
    }
    let row: Option<(Uuid, String, String, Option<String>)> = sqlx::query_as(
        "update e_campaign_recipient set status = case $3 when 'Sent' then 'Sent' when 'Failed' then 'Failed' else 'Skipped' end, \
         sent_at = case when $3 = 'Sent' then $4 end, error = case when $3 = 'Failed' then $5 end, \
         skip_reason = case when $3 = 'Withheld' then 'Mail withheld it: consent withdrawn or processing restricted' end, \
         message_id = $6, version = version + 1, updated_at = now() \
         where tenant_id = $1 and communication = $2 and status = 'Queued' returning id, email, status, error",
    )
    .bind(tenant)
    .bind(communication)
    .bind(status)
    .bind(util::now())
    .bind(&error)
    .bind(&message_id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((recipient, email, status, error)) = row
        && status == "Failed"
        && error.as_deref().is_some_and(mailbox_unknown)
    {
        apply(k, sys, &mut tx, &email, Some(recipient), Kind::Hard, "rejected by the receiving server").await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Applies one bounce or complaint: to the recipient (when known), its contact and its address.
pub async fn apply(k: &Kernel, sys: &Ctx, tx: &mut Tx, email: &str, recipient: Option<Uuid>, kind: Kind, source: &str) -> Result<()> {
    let tenant = sys.tenant;
    let email = email.trim().to_lowercase();
    if let Some(r) = recipient {
        sqlx::query(
            "update e_campaign_recipient set bounced_at = case when $3 = 'Complaint' then bounced_at else coalesce(bounced_at, now()) end, \
             bounce_type = case when $3 = 'Hard' then 'Hard' when $3 = 'Soft' then coalesce(bounce_type, 'Soft') else bounce_type end, \
             complained_at = case when $3 = 'Complaint' then coalesce(complained_at, now()) else complained_at end, version = version + 1, updated_at = now() \
             where tenant_id = $1 and id = $2",
        )
        .bind(tenant)
        .bind(r)
        .bind(format!("{kind:?}"))
        .execute(&mut **tx)
        .await?;
    }
    let found: Option<(Uuid, String, i64)> =
        sqlx::query_as("select id, consent_status, coalesce(soft_bounce_count, 0) from e_marketing_contact where tenant_id = $1 and email = $2 for update")
            .bind(tenant)
            .bind(&email)
            .fetch_optional(&mut **tx)
            .await?;
    let source = util::cut(source, 150);
    let Some((contact, consent, soft)) = found else {
        // Not a contact (any more): the address is still never mailed again.
        match kind {
            Kind::Hard => contact::suppress(tx, tenant, &email, "Hard Bounce", &source).await?,
            Kind::Complaint => contact::suppress(tx, tenant, &email, "Complaint", &source).await?,
            Kind::Soft => {}
        }
        return Ok(());
    };
    let patch = match kind {
        Kind::Complaint if consent != "Complained" => {
            Some(values([("consent_status", json!("Complained")), ("consent_source", json!(format!("complaint: {source}")))]))
        }
        Kind::Hard if matches!(consent.as_str(), "Subscribed" | "Pending") => {
            Some(values([("consent_status", json!("Bounced")), ("consent_source", json!(format!("hard bounce: {source}")))]))
        }
        Kind::Soft => {
            let limit = util::settings(tx, tenant).await?.soft_bounce_limit;
            let count = soft + 1;
            if count >= limit && matches!(consent.as_str(), "Subscribed" | "Pending") {
                Some(values([
                    ("soft_bounce_count", json!(count)),
                    ("consent_status", json!("Bounced")),
                    ("consent_source", json!(format!("soft bounces: {count} in a row ({source})"))),
                ]))
            } else {
                k.set_values_tx(sys, tx, "MarketingContact", contact, values([("soft_bounce_count", json!(count))])).await?;
                None
            }
        }
        _ => None,
    };
    match patch {
        Some(p) => {
            k.update_tx(sys, tx, "MarketingContact", contact, p, None).await?;
        }
        // Already opted out or bounced: the address is suppressed all the same.
        None if kind == Kind::Hard => contact::suppress(tx, tenant, &email, "Hard Bounce", &source).await?,
        None => {}
    }
    Ok(())
}

/// A bounce or complaint a mail provider reported through a connection (`DeliveryEvent`, written by the connection's mapping
/// as the system, once per provider event). The first save applies it to the recipient, the contact and the suppression
/// list through `apply`, the function the signed webhook uses, in the same transaction.
pub struct DeliveryEventHook;

#[async_trait]
impl DocHook for DeliveryEventHook {
    async fn validate(&self, hc: &mut HookCtx<'_>, _doc: &Doc) -> Result<()> {
        if hc.ctx.is_system { Ok(()) } else { Err(Error::Forbidden("delivery events are written by connections".into())) }
    }

    async fn before_delete(&self, hc: &mut HookCtx<'_>, _doc: &Doc) -> Result<()> {
        if hc.ctx.is_system { Ok(()) } else { Err(Error::Forbidden("delivery events are written by connections".into())) }
    }

    async fn after_save(&self, hc: &mut HookCtx<'_>, doc: &Doc, old: Option<&Doc>) -> Result<()> {
        if old.is_some() {
            return Ok(());
        }
        let (tenant, event) = (hc.ctx.tenant, util::doc_id(doc)?);
        let sys = util::sys(hc.ctx);
        let text = |k: &str| doc.get(k).and_then(|v| v.as_str()).map(str::trim).filter(|v| !v.is_empty());
        let Some(kind) = text("kind").and_then(|k| Kind::parse(k, text("bounce_type"))) else {
            return hc.kernel.set_values_tx(&sys, hc.tx, "DeliveryEvent", event, values([("outcome", json!("Ignored"))])).await;
        };
        let email = text("email").map(str::to_lowercase);
        let found = crate::public::find_recipient(hc.tx, tenant, None, text("message_id"), email.as_deref(), None).await?;
        let Some(address) = found.as_ref().map(|f| f.1.clone()).or(email) else {
            return hc.kernel.set_values_tx(&sys, hc.tx, "DeliveryEvent", event, values([("outcome", json!("Ignored"))])).await;
        };
        let source = format!("{}: {}", text("via_connection").unwrap_or("connection"), util::cut(text("reason").unwrap_or_default(), 120));
        apply(hc.kernel, &sys, hc.tx, &address, found.as_ref().map(|f| f.0), kind, &source).await?;
        let mut v = values([("outcome", json!("Applied"))]);
        if let Some((r, _)) = found {
            v.insert("recipient".into(), json!(r.to_string()));
        }
        hc.kernel.set_values_tx(&sys, hc.tx, "DeliveryEvent", event, v).await
    }
}

/// A human open or click proves the mailbox works: soft bounces start counting again.
pub async fn engaged(tx: &mut Tx, tenant: Uuid, contact: Uuid) -> Result<()> {
    sqlx::query("update e_marketing_contact set soft_bounce_count = 0 where tenant_id = $1 and id = $2 and soft_bounce_count > 0")
        .bind(tenant)
        .bind(contact)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_provider_events() {
        assert_eq!(Kind::parse("hard", None), Some(Kind::Hard));
        assert_eq!(Kind::parse("Bounce", Some("Transient")), Some(Kind::Soft));
        assert_eq!(Kind::parse("bounce", Some("Permanent")), Some(Kind::Hard));
        assert_eq!(Kind::parse("spamreport", None), Some(Kind::Complaint));
        assert_eq!(Kind::parse("delivered", None), None);
        assert!(mailbox_unknown("SMTP: permanent error (550): 5.1.1 No such user"));
        assert!(mailbox_unknown("550 User unknown"));
        assert!(!mailbox_unknown("SMTP: permanent error (554): 5.7.1 Message rejected as spam"));
        assert!(!mailbox_unknown("the SMTP server did not answer in time"));
    }
}
