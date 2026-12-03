//! Campaigns: email marketing on top of the Mail app — contacts with consent evidence, segments
//! compiled to parameterized SQL, campaigns with A/B tests sent in claimed batches, journeys,
//! open and click tracking, bounces and complaints, a suppression list and double opt-in forms.
//!
//! Emails are `Communication` records of the Mail app (`comms`), which delivers them after commit
//! with its accounts, retries and limits. Hooks are registered per entity, so a tenant without
//! the package never runs them; the public endpoints are a `Site` (see packages/campaigns/README.md).

mod attribution;
mod builder;
mod campaign;
mod channels;
mod check;
mod contact;
mod crm;
mod deliverability;
mod delivery;
#[doc(hidden)]
pub use delivery::settle as settle_mail;
mod events;
mod import;
mod issue;
mod journey;
mod keys;
mod public;
mod render;
mod reports;
mod segment;
mod send;
mod topics;
mod util;

pub use public::machine_open;

use ferrum_domain::reports::ReportSource;
use ferrum_kernel::outbox::PRIORITY_BULK;
use ferrum_kernel::{Ctx, Error, HookRegistry, Kernel, Result, Trace};
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

/// Time one maintenance round may spend per tenant advancing journeys and sending campaign
/// batches (work started before the budget runs out is finished).
const JOURNEY_BUDGET: Duration = Duration::from_secs(15);
const SEND_BUDGET: Duration = Duration::from_secs(30);

include!(concat!(env!("OUT_DIR"), "/packages.rs"));
include!(concat!(env!("OUT_DIR"), "/ui.rs"));

/// This app's manifest (`app.yaml`).
pub const MANIFEST: &str = include_str!("../app.yaml");

/// This app's metadata packages, embedded at build time.
pub fn packages() -> std::result::Result<Vec<ferrum_meta::Package>, ferrum_meta::MetaError> {
    ferrum_meta::catalog::load_embedded(EMBEDDED)
}

/// Registers this app's document hooks and its public endpoints.
/// Call it inside the platform's registration of the app, `hooks.app("campaigns", …)`: it takes its own vault handle
/// there, which reads its secret fields (`keys.rs`).
pub fn register(hooks: &mut HookRegistry) {
    let site: Arc<dyn ferrum_kernel::Site> = Arc::new(public::CampaignsSite);
    keys::remember(&site, hooks.vault());
    hooks
        .register("MarketingContact", Arc::new(contact::ContactHook))
        .register("EmailSuppression", Arc::new(contact::SuppressionHook))
        .register("MarketingSegment", Arc::new(segment::SegmentHook))
        .register("AudienceImport", Arc::new(import::ImportHook))
        .register("EmailCampaign", Arc::new(campaign::CampaignHook))
        .register("CampaignRecipient", Arc::new(public::RecipientGuard))
        .register("MarketingJourney", Arc::new(journey::JourneyHook))
        .register("JourneyEnrollment", Arc::new(journey::EnrollmentHook))
        .register("SubscriptionForm", Arc::new(public::FormHook))
        .register("CampaignSettings", Arc::new(public::SettingsHook))
        .register("TopicSubscription", Arc::new(topics::SubscriptionHook))
        .register("DeliveryEvent", Arc::new(delivery::DeliveryEventHook))
        .register("MarketingTopic", Arc::new(issue::TopicHook))
        .register("SendingDomain", Arc::new(deliverability::DomainHook))
        .add_event_sink(Arc::new(events::JourneySink))
        .add_event_sink(Arc::new(delivery::MailSettled))
        .add_site(util::PACKAGE, site);
    hooks.add_personal_held(Arc::new(topics::Erased));
}

/// This app's reports.
pub fn reports() -> Vec<Arc<dyn ReportSource>> {
    vec![Arc::new(reports::CampaignReports)]
}

/// Periodic upkeep of one workspace: the platform runs it about once a minute, on whichever replica is free; it must be
/// idempotent and cheap. Record delivery outcomes, move journeys, start and send campaigns, purge old bookkeeping. A
/// failing step is logged and does not stop the others; the first error is returned.
pub async fn maintenance(k: &Kernel, tenant: Uuid) -> Result<()> {
    let sys = Ctx::system(tenant, k.registry.schema(tenant).await?);
    let mut first_error: Option<Error> = None;
    // Sending to a list waits behind what people are waiting for (a reset link, an invitation).
    let bulk = || Trace::at_priority(PRIORITY_BULK);
    let steps = [
        ("delivery", delivery::sync(k, &sys).await),
        ("messages", channels::sync(k, &sys).await.map(|n| n as usize)),
        ("segments", segment::run(k, &sys).await),
        ("journeys", bulk().scope(journey::run(k, &sys, JOURNEY_BUDGET)).await),
        ("campaigns", bulk().scope(campaign::run(k, &sys, SEND_BUDGET)).await),
        ("attribution", attribution::run(k, &sys).await.map(|n| n as usize)),
        ("crm", crm::run(k, &sys).await),
        ("purge", purge(k, tenant).await),
    ];
    for (step, outcome) in steps {
        if let Err(e) = outcome {
            tracing::warn!(%tenant, step, "campaigns maintenance failed: {e}");
            first_error.get_or_insert(e);
        }
    }
    first_error.map_or(Ok(()), Err)
}

/// Old webhook deduplication keys and contact change history.
async fn purge(k: &Kernel, tenant: Uuid) -> Result<usize> {
    let mut tx = k.db.tenant_tx(tenant).await?;
    let a = sqlx::query("delete from campaigns_webhook_event where tenant_id = $1 and received_at < now() - interval '30 days'")
        .bind(tenant)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    let b = sqlx::query("delete from campaigns_contact_change where tenant_id = $1 and changed_at < now() - interval '25 months'")
        .bind(tenant)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    // Events matter while their person is in the journey.
    let c = sqlx::query(
        "delete from campaigns_journey_event v where tenant_id = $1 and not exists (select 1 from e_journey_enrollment e where e.tenant_id = v.tenant_id \
         and e.journey = v.journey_id and e.contact = v.contact_id and e.status = 'Active')",
    )
    .bind(tenant)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    Ok((a + b + c) as usize)
}

#[cfg(test)]
mod tests {
    /// Mail's mails and accounts are reached through Mail's operations and events, never by reading its tables (this file
    /// names them, so it is the one source left out).
    #[test]
    fn no_source_reads_mails_mail_or_account_tables() {
        let sources = [
            ("attribution", include_str!("attribution.rs")),
            ("builder", include_str!("builder.rs")),
            ("campaign", include_str!("campaign.rs")),
            ("channels", include_str!("channels.rs")),
            ("check", include_str!("check.rs")),
            ("contact", include_str!("contact.rs")),
            ("crm", include_str!("crm.rs")),
            ("deliverability", include_str!("deliverability.rs")),
            ("delivery", include_str!("delivery.rs")),
            ("events", include_str!("events.rs")),
            ("import", include_str!("import.rs")),
            ("issue", include_str!("issue.rs")),
            ("journey", include_str!("journey.rs")),
            ("keys", include_str!("keys.rs")),
            ("public", include_str!("public.rs")),
            ("render", include_str!("render.rs")),
            ("reports", include_str!("reports.rs")),
            ("segment", include_str!("segment.rs")),
            ("send", include_str!("send.rs")),
            ("topics", include_str!("topics.rs")),
            ("util", include_str!("util.rs")),
        ];
        for (name, text) in sources {
            for table in ["e_communication", "e_email_account"] {
                assert!(!text.contains(table), "src/{name}.rs reads {table}: ask Mail's operation or hear its event");
            }
        }
    }

    #[test]
    fn shipped_connections_are_ones_the_platform_takes() {
        let package = super::packages().expect("app packages").into_iter().find(|p| p.name() == "campaigns").expect("the campaigns package");
        let offered = &package.manifest.connections;
        assert_eq!(offered.len(), 2, "Postmark and SparkPost");
        for c in offered {
            let d: ferrum_kernel::connections::Description = serde_json::from_value(c["description"].clone()).expect("a description");
            assert_eq!(d.problem(), None, "{c}");
            assert!(d.apps.iter().any(|a| a == "campaigns"));
            let map = d.inbound.as_ref().and_then(|i| i.map.as_ref()).expect("an inbound mapping");
            assert_eq!(map.entity, "DeliveryEvent");
            assert!(map.run_as.is_some() && map.set.is_empty(), "written as the system, and a notice that finds its record changes nothing");
            if c["name"] == "sparkpost_bounces" {
                assert_eq!(d.meta.as_ref().and_then(|m| m["unverified"].as_bool()), Some(true), "what was not read on the provider's page says so");
            }
        }
    }

    #[test]
    fn packages_are_valid() {
        let mut all = ferrum_domain::packages().expect("platform packages");
        all.extend(ferrum_app_comms::packages().expect("mail packages"));
        // The CRM link builds on CRM's packages (and CRM's ERP connector on ERP's).
        all.extend(ferrum_app_erp::packages().expect("ERP's packages"));
        all.extend(ferrum_app_crm::packages().expect("crm packages"));
        all.extend(super::packages().expect("app packages"));
        let catalog = ferrum_meta::Catalog::from_packages(all).unwrap_or_else(|e| panic!("{e}"));
        let schema = ferrum_meta::effective::build(&catalog, &["campaigns".to_string()], &[], 1).unwrap_or_else(|e| panic!("{e}"));
        assert!(schema.warnings.is_empty(), "{:?}", schema.warnings);
        assert!(schema.entity("CampaignSettings").is_some_and(|e| e.secret_fields().count() == 2));
        assert!(schema.entity("DeliveryEvent").is_some());
        assert!(schema.entity("EmailCampaign").is_some_and(|e| e.is_submittable()));
        assert!(super::MANIFEST.contains("packages: [campaigns]"));
    }

    #[test]
    fn the_interface_is_a_release_the_platform_takes() {
        let m = ferrum_apps::AppManifest::parse(super::MANIFEST).expect("app.yaml");
        assert_eq!(m.routes(), vec![("campaigns".to_string(), vec![])]);
        let files = super::UI.iter().map(|(p, b)| (p.to_string(), b.to_vec())).collect();
        let ui = ferrum_apps::ui::prepare("campaigns", files).expect("ui/dist is an interface release");
        assert!(super::UI.iter().any(|(p, _)| *p == "index.html") && !super::UI.iter().any(|(p, _)| p.starts_with('.')), "{}", ui.digest);
    }
}
