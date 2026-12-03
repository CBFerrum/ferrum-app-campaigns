//! The gap-closing items against a real PostgreSQL (`FERRUM_CAMPAIGNS_GC_TEST_DATABASE_URL`, default
//! `postgres://ferrum:ferrum@localhost:5432/ferrum_campaigns_gc_test`), reset first. Each item is one section of
//! one scenario, written before its code.

mod common;

use common::*;
use ferrum_kernel::capability::Invocation;
use ferrum_kernel::{Ctx, Doc};
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use uuid::Uuid;

#[test]
fn gap_closing_items() {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().thread_stack_size(16 << 20).build().unwrap();
    rt.block_on(async { tokio::spawn(scenario()).await.unwrap() });
}

async fn scenario() {
    let (t, mgr, smtp) = boot("FERRUM_CAMPAIGNS_GC_TEST_DATABASE_URL", "ferrum_campaigns_gc_test").await;
    for (email, first) in [("asha@x.test", "Asha"), ("ben@x.test", "Ben")] {
        t.insert(&mgr, "MarketingContact", json!({"email": email, "first_name": first})).await;
    }
    segments_k0(&t, &mgr).await;
    journey_email_refused_by_the_platform_is_skipped(&t, &mgr).await;
    frequency_cap(&t, &mgr).await;
    pause_and_resume(&t, &mgr).await;
    send_time(&t, &mgr).await;
    let known = mail_through_mail(&t, &mgr, smtp).await;
    provider_notices(&t, &mgr, &known).await;
    designs(&t, &mgr).await;
    one_issue(&t, &mgr).await;
    the_funnel_says_who_is_in_each_step(&t, &mgr).await;
    proven_addresses(&t, &mgr).await;
    told_to_crm(&t, &mgr).await;
}

async fn settings_of(t: &T) -> Uuid {
    uid(&t.list("CampaignSettings", json!({})).await[0])
}

async fn people(t: &T, mgr: &Ctx, domain: &str, n: usize) -> Vec<Uuid> {
    let mut out = Vec::new();
    for i in 0..n {
        out.push(uid(&t.insert(mgr, "MarketingContact", json!({"email": format!("p{i:02}@{domain}")})).await));
    }
    out
}

/// A segment of everyone at `domain`.
async fn at_domain(t: &T, mgr: &Ctx, domain: &str) -> Value {
    let rule = json!({"rule_type": "Contact Field", "field": "Email", "operator": "Ends With", "value": format!("@{domain}")});
    let s = uid(&t.insert(mgr, "MarketingSegment", json!({"segment_name": domain, "match_type": "All", "rules": [rule]})).await);
    json!([{"segment": s.to_string()}])
}

fn campaign(name: &str, audience: &Value) -> Value {
    json!({"campaign_name": name, "subject": "Hello", "content": "<p>Hello</p>", "audience": audience})
}

/// A journey that mails on a change of the attribute `plan`, activated.
async fn plan_journey(t: &T, mgr: &Ctx, name: &str) -> Uuid {
    let j = uid(&t
        .insert(
            mgr,
            "MarketingJourney",
            json!({"journey_name": name, "trigger_type": "Attribute Changed", "trigger_attribute": "plan",
                   "steps": [{"step_type": "Send Email", "subject": "Your plan", "content": "<p>Plan</p>"}]}),
        )
        .await);
    t.action(mgr, "MarketingJourney", j, "activate", json!({})).await;
    j
}

/// campaigns-1: a journey email the platform refuses is Skipped at once, in the same transaction.
async fn journey_email_refused_by_the_platform_is_skipped(t: &T, mgr: &Ctx) {
    let rex = uid(&t.insert(mgr, "MarketingContact", json!({"email": "rex@j.test"})).await);
    t.k.restrict_processing(&t.admin, "rex@j.test", "asked").await.expect("restricted");
    let j = plan_journey(t, mgr, "Skip journey").await;
    t.update(mgr, "MarketingContact", rex, json!({"attributes": {"plan": "pro"}})).await;
    t.maint().await;
    let rows = t.list("CampaignRecipient", json!({"journey": j.to_string()})).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    let r = &rows[0];
    assert_eq!(r["status"], json!("Skipped"), "{r:?}");
    assert!(r["skip_reason"].as_str().is_some_and(|w| !w.is_empty()) && r["communication"].is_null() && r["queued_at"].is_null(), "{r:?}");
    let logged: i64 = t
        .scalar("select count(*) from campaigns_journey_log where tenant_id = $1 and journey_id = (select id from e_marketing_journey where tenant_id = $1 and journey_name = 'Skip journey') and outcome like 'skipped%' and $2::uuid is null", None)
        .await;
    assert_eq!(logged, 1);
    assert_eq!(t.list("JourneyEnrollment", json!({"journey": j.to_string()})).await[0]["status"], json!("Completed"), "it moved past the step");
}

async fn mailed(t: &T, campaign: Uuid) -> Vec<String> {
    let mut to: Vec<String> = t
        .list("CampaignRecipient", json!({"campaign": campaign.to_string()}))
        .await
        .iter()
        .filter(|r| !r["communication"].is_null())
        .map(|r| r["email"].as_str().unwrap().to_string())
        .collect();
    to.sort();
    to
}

/// campaigns-2: the frequency cap, for campaigns and journeys, with the operational exemption.
async fn frequency_cap(t: &T, mgr: &Ctx) {
    let settings = settings_of(t).await;
    t.update(mgr, "CampaignSettings", settings, json!({"frequency_cap": 1, "frequency_days": 7})).await;
    let ana = uid(&t.insert(mgr, "MarketingContact", json!({"email": "ana@f.test"})).await);
    let bo = uid(&t.insert(mgr, "MarketingContact", json!({"email": "bo@f.test"})).await);
    let only_ana = {
        let rule = json!({"rule_type": "Contact Field", "field": "Email", "operator": "Equals", "value": "ana@f.test"});
        let s = uid(&t.insert(mgr, "MarketingSegment", json!({"segment_name": "ana", "match_type": "All", "rules": [rule]})).await);
        json!([{"segment": s.to_string()}])
    };
    let both = at_domain(t, mgr, "f.test").await;
    // the_cap_leaves_a_person_out_of_a_campaign
    let (a, to) = t.send(mgr, campaign("A", &only_ana)).await;
    assert_eq!(to, ["ana@f.test"]);
    let (b, to) = t.send(mgr, campaign("B", &both)).await;
    assert_eq!(to, ["bo@f.test"], "Ana already had her one this week");
    let row = &t.list("CampaignRecipient", json!({"campaign": b.to_string(), "email": "ana@f.test"})).await[0];
    assert_eq!((row["status"].clone(), row["skip_reason"].clone()), (json!("Skipped"), json!("frequency cap")), "{row:?}");
    let _ = a;
    // the review counts them the way sending does
    let c = uid(&t.insert(mgr, "EmailCampaign", campaign("C", &both)).await);
    let check = t.action(mgr, "EmailCampaign", c, "audience_check", json!({})).await;
    assert_eq!(check["capped"], json!(2), "both have their one now: {check}");
    // an_operational_topic_passes_the_cap, and its mail does not count toward the next promotional one
    let service = uid(&t.insert(mgr, "MarketingTopic", json!({"topic_name": "Service", "category": "Operational"})).await);
    let mut notice = campaign("Notice", &only_ana);
    notice["topic"] = json!(service.to_string());
    let (_, to) = t.send(mgr, notice).await;
    assert_eq!(to, ["ana@f.test"], "an operational topic is not held back");
    let cap_after: i64 = t
        .scalar("select count(*) from e_campaign_recipient r join e_marketing_topic tp on tp.id = r.topic where r.tenant_id = $1 and tp.category = 'Operational' and r.communication is not null and $2::uuid is null", None)
        .await;
    assert_eq!(cap_after, 1);
    t.exec("update e_campaign_recipient set queued_at = now() - interval '8 days' where tenant_id = $1 and contact = (select id from e_marketing_contact where tenant_id = $1 and email = 'bo@f.test') and $2::uuid is null", None).await;
    let (d, to) = t.send(mgr, campaign("D", &both)).await;
    assert_eq!(to, ["bo@f.test"], "Bo's old email left the window; Ana's operational one never counted but her promotional A did");
    let _ = (d, ana, bo);

    // a_journey_step_waits_for_the_cap
    let jay = uid(&t.insert(mgr, "MarketingContact", json!({"email": "jay@g.test"})).await);
    let seg = at_domain(t, mgr, "g.test").await;
    let (_, to) = t.send(mgr, campaign("Jay's first", &seg)).await;
    assert_eq!(to, ["jay@g.test"]);
    let j = plan_journey(t, mgr, "Capped journey").await;
    t.update(mgr, "MarketingContact", jay, json!({"attributes": {"plan": "pro"}})).await;
    t.maint().await;
    assert!(t.list("CampaignRecipient", json!({"journey": j.to_string()})).await.is_empty(), "no row is made while the cap holds");
    let e = &t.list("JourneyEnrollment", json!({"journey": j.to_string()})).await[0];
    assert_eq!((e["status"].clone(), e["current_step"].clone()), (json!("Active"), json!(1)), "{e:?}");
    let waits: i64 = t
        .scalar(&format!("select count(*) from campaigns_journey_log where tenant_id = $1 and journey_id = '{j}' and outcome = 'waiting: frequency cap' and $2::uuid is null"), None)
        .await;
    assert_eq!(waits, 1);
    let later: bool = t
        .scalar(
            &format!("select next_run_at > now() + interval '1 day' from e_journey_enrollment where tenant_id = $1 and journey = '{j}' and $2::uuid is null"),
            None,
        )
        .await;
    assert!(later, "the step waits until the counted email leaves the window");
    t.exec("update e_campaign_recipient set queued_at = now() - interval '8 days' where tenant_id = $1 and contact = $2", Some(jay)).await;
    t.exec(
        &format!("update e_journey_enrollment set next_run_at = now() - interval '1 second' where tenant_id = $1 and journey = '{j}' and $2::uuid is null"),
        None,
    )
    .await;
    t.maint().await;
    let sent = t.list("CampaignRecipient", json!({"journey": j.to_string()})).await;
    assert!(sent.len() == 1 && !sent[0]["communication"].is_null(), "{sent:?}");

    // two_senders_never_pass_the_cap
    let crowd = people(t, mgr, "h.test", 20).await;
    let all = at_domain(t, mgr, "h.test").await;
    for name in ["Two A", "Two B"] {
        let c = uid(&t.insert(mgr, "EmailCampaign", campaign(name, &all)).await);
        t.k.submit(mgr, "EmailCampaign", c, None).await.expect("submit");
    }
    for _ in 0..3 {
        tokio::join!(t.maint(), t.maint());
    }
    let over: i64 = t
        .scalar("select count(*) from (select r.contact from e_campaign_recipient r join e_marketing_contact c on c.id = r.contact where r.tenant_id = $1 and c.email like '%@h.test' and r.communication is not null and $2::uuid is null group by r.contact having count(*) > 1) x", None)
        .await;
    assert_eq!(over, 0, "nobody went past the cap");
    let once: i64 = t
        .scalar("select count(distinct contact) from e_campaign_recipient r join e_marketing_contact c on c.id = r.contact where r.tenant_id = $1 and c.email like '%@h.test' and r.communication is not null and $2::uuid is null", None)
        .await;
    assert_eq!(once as usize, crowd.len(), "and each got exactly one");
    t.update(mgr, "CampaignSettings", settings, json!({"frequency_cap": 0})).await;
}

/// campaigns-2: a campaign pauses itself on complaints, a manager resumes it, and the pause does not repeat.
async fn pause_and_resume(t: &T, mgr: &Ctx) {
    let settings = settings_of(t).await;
    t.update(mgr, "CampaignSettings", settings, json!({"pause_complaint_percent": "1", "pause_after_sent": 50})).await;
    people(t, mgr, "z.test", 60).await;
    let aud = at_domain(t, mgr, "z.test").await;
    let mut v = campaign("Big", &aud);
    v["hourly_limit"] = json!(55);
    let (c, to) = t.send(mgr, v).await;
    assert_eq!(to.len(), 55);
    t.exec("update e_campaign_recipient set complained_at = now() where tenant_id = $1 and campaign = (select id from e_email_campaign where tenant_id = $1 and campaign_name = 'Big') and communication is not null and email = 'p00@z.test' and $2::uuid is null", None).await;
    t.maint().await;
    let doc = t.get("EmailCampaign", c).await;
    assert_eq!((doc["status"].clone(), doc["pause_cause"].clone()), (json!("Paused"), json!("Complaints")), "{doc:?}");
    assert!(doc["paused_at"].is_string() && doc["pause_rate"].as_str().is_some_and(|r| r.parse::<f64>().unwrap() >= 1.0), "{doc:?}");
    let pending = t.list("CampaignRecipient", json!({"campaign": c.to_string(), "status": "Pending"})).await.len();
    assert_eq!(pending, 5, "what waits stays Pending");
    let notices: i64 = t
        .scalar(
            "select count(*) from message_send where tenant_id = $1 and template = 'campaigns.campaign_paused' and channel = 'inapp' and $2::uuid is null",
            None,
        )
        .await;
    assert_eq!(notices, 1, "the maker is told");
    t.maint().await;
    assert_eq!(t.list("CampaignRecipient", json!({"campaign": c.to_string(), "status": "Pending"})).await.len(), 5, "a paused campaign sends nothing");
    // resume_needs_submit, and only a paused campaign resumes
    let uma = t.person("uma@acme.test", "Campaign Writer", json!([{"entity": "EmailCampaign", "read": true, "write": true}])).await;
    hidden_or_refused(t.k.run_action(&uma, "EmailCampaign", c, "resume", json!({})).await);
    // resume_repeats_once
    let inv = || Invocation::new("campaigns.email_campaign.resume", json!({"id": c.to_string()})).key("resume-1");
    let first = t.k.invoke(mgr, inv()).await.expect("resumed");
    assert!(!first.repeated);
    assert!(t.k.invoke(mgr, inv()).await.expect("repeat").repeated, "the same key answers repeated");
    hidden_or_refused(t.k.run_action(mgr, "EmailCampaign", c, "resume", json!({})).await);
    // a_resumed_campaign_is_not_paused_again
    t.exec("update e_campaign_recipient set queued_at = now() - interval '2 hours' where tenant_id = $1 and $2::uuid is null", None).await;
    t.maint().await;
    t.maint().await;
    let doc = t.get("EmailCampaign", c).await;
    assert_eq!((doc["status"].clone(), doc["resumed_by"].clone()), (json!("Sent"), json!("mgr@acme.test")), "{doc:?}");
    // off until a rate is set: complaints stop nothing
    t.update(mgr, "CampaignSettings", settings, json!({"pause_complaint_percent": null})).await;
    people(t, mgr, "y.test", 60).await;
    let aud = at_domain(t, mgr, "y.test").await;
    let (c2, _) = t.send(mgr, campaign("Unjudged", &aud)).await;
    t.exec("update e_campaign_recipient set complained_at = now() where tenant_id = $1 and campaign = (select id from e_email_campaign where tenant_id = $1 and campaign_name = 'Unjudged') and email like 'p0%' and $2::uuid is null", None).await;
    t.maint().await;
    assert_eq!(t.get("EmailCampaign", c2).await["status"], json!("Sent"));
}

fn hour_of(hours: &[i32]) -> String {
    serde_json::to_string(hours).unwrap()
}

/// campaigns-3: each person's own send time.
async fn send_time(t: &T, mgr: &Ctx) {
    use chrono::{DateTime, Duration, NaiveTime, TimeZone, Utc};
    use chrono_tz::Tz;
    // a_zone_must_be_one_the_database_knows
    let sol = uid(&t.insert(mgr, "MarketingContact", json!({"email": "sol@t.test"})).await);
    refused(t.k.update(mgr, "MarketingContact", sol, obj(json!({"time_zone": "Mars/Olympus"})), None).await);
    t.update(mgr, "MarketingContact", sol, json!({"time_zone": "Asia/Kolkata"})).await;
    assert_eq!(t.get("MarketingContact", sol).await["time_zone"], json!("Asia/Kolkata"));
    // send_time_is_refused_with_an_ab_test_and_for_text
    let aud = at_domain(t, mgr, "t.test").await;
    let mut bad = campaign("Bad A/B", &aud);
    bad["send_time"] = json!("Local Time");
    bad["ab_test"] = json!(true);
    bad["variants"] = json!([{"variant": "A", "subject": "a", "content": "<p>a</p>"}, {"variant": "B", "subject": "b", "content": "<p>b</p>"}]);
    refused(t.k.insert(mgr, "EmailCampaign", obj(bad)).await);
    let mut text = campaign("Bad text", &aud);
    text["send_time"] = json!("Best Hour");
    text["channel"] = json!("Text Message");
    refused(t.k.insert(mgr, "EmailCampaign", obj(text)).await);
    // opens_are_counted_in_the_persons_hour
    let (c0, _) = t.send(mgr, campaign("First", &aud)).await;
    let rid = t.recipient_of(c0, "sol@t.test").await;
    let open = |rid: Uuid| async move {
        let mut mac = Hmac::<Sha256>::new_from_slice(&t.key().await).unwrap();
        mac.update(format!("open:{rid}").as_bytes());
        format!("/o/{}.{}.gif", rid.simple(), hex::encode(&mac.finalize().into_bytes()[..16]))
    };
    let path = open(rid).await;
    let hour_in = |zone: &str| Utc::now().with_timezone(&zone.parse::<Tz>().unwrap()).format("%H").to_string().parse::<usize>().unwrap();
    let before = hour_in("Asia/Kolkata");
    t.site_ua("GET", &path, "", "Mozilla/5.0").await;
    let machine = t.get("MarketingContact", sol).await;
    assert!(machine["open_hours"].is_null(), "a machine open changes nothing: {machine:?}");
    t.site_ua("GET", &path, "", "Mozilla/5.0 (Macintosh) Test").await;
    let after = hour_in("Asia/Kolkata");
    let hours: Vec<i64> = t.get("MarketingContact", sol).await["open_hours"].as_array().unwrap().iter().map(|v| v.as_i64().unwrap()).collect();
    assert_eq!((hours.len(), hours.iter().sum::<i64>()), (24, 1), "{hours:?}");
    assert!(hours[before] == 1 || hours[after] == 1, "{hours:?} at {before}..{after}");
    // a person's own update of open_hours changes nothing; a new zone clears the counts
    t.update(mgr, "MarketingContact", sol, json!({"open_hours": [9, 9]})).await;
    assert_eq!(t.get("MarketingContact", sol).await["open_hours"].as_array().unwrap().len(), 24);
    t.update(mgr, "MarketingContact", sol, json!({"time_zone": "Europe/Paris"})).await;
    assert!(t.get("MarketingContact", sol).await["open_hours"].is_null());

    // local_time_goes_when_each_clock_shows_it, nobody_gets_it_before_their_time
    let zones = [("home", None), ("east", Some("Asia/Kolkata")), ("west", Some("America/Los_Angeles")), ("odd", Some("Pacific/Auckland"))];
    for (name, zone) in zones {
        let id = uid(&t.insert(mgr, "MarketingContact", json!({"email": format!("{name}@lt.test")})).await);
        if let Some(z) = zone {
            t.update(mgr, "MarketingContact", id, json!({"time_zone": z})).await;
        }
    }
    let lt = at_domain(t, mgr, "lt.test").await;
    let schedule = Utc::now() - Duration::minutes(1);
    let mut v = campaign("Local", &lt);
    v["send_time"] = json!("Local Time");
    let c = uid(&t.insert(mgr, "EmailCampaign", v).await);
    t.k.submit(mgr, "EmailCampaign", c, None).await.expect("submit");
    t.exec(&format!("update e_email_campaign set schedule_at = '{}' where tenant_id = $1 and id = '{c}' and $2::uuid is null", schedule.to_rfc3339()), None)
        .await;
    t.maint().await;
    let expected = |zone: Option<&str>| -> DateTime<Utc> {
        let ws: Tz = "UTC".parse().unwrap();
        let z: Tz = zone.map(|z| z.parse().unwrap()).unwrap_or(ws);
        let tod: NaiveTime = schedule.with_timezone(&ws).time();
        let l = schedule.with_timezone(&z).naive_local();
        let mut d = l.date().and_time(tod);
        if d < l {
            d += Duration::days(1);
        }
        z.from_local_datetime(&d).earliest().unwrap().with_timezone(&Utc)
    };
    let now = Utc::now();
    for (name, zone) in zones {
        let row = &t.list("CampaignRecipient", json!({"campaign": c.to_string(), "email": format!("{name}@lt.test")})).await[0];
        let at: DateTime<Utc> = row["send_after"].as_str().unwrap().parse().unwrap();
        let want = expected(zone);
        assert!((at - want).num_seconds().abs() <= 1, "{name}: {at} vs {want}");
        let due = want <= now;
        assert_eq!(row["status"] == json!("Pending"), !due, "{name}: {row:?}");
        assert!(at - schedule <= Duration::hours(25), "within a day of the start");
    }
    for _ in 0..3 {
        t.maint().await;
    }
    let waiting = t.list("CampaignRecipient", json!({"campaign": c.to_string(), "status": "Pending"})).await.len();
    assert_eq!(waiting, zones.iter().filter(|(_, z)| expected(*z) > Utc::now()).count(), "nobody is handed it before their time");
    assert_eq!(t.get("EmailCampaign", c).await["status"], json!("Sending"));
    t.exec("update e_campaign_recipient set send_after = now() - interval '1 minute' where tenant_id = $1 and status = 'Pending' and $2::uuid is null", None)
        .await;
    t.maint().await;
    t.maint().await;
    assert_eq!(t.get("EmailCampaign", c).await["status"], json!("Sent"));

    // best_hour_uses_the_most_opened_hour
    let shape = |top: &[(usize, i32)]| {
        let mut h = vec![0; 24];
        for (i, n) in top {
            h[*i] = *n;
        }
        hour_of(&h)
    };
    let shapes = [("a", shape(&[(20, 5), (7, 2), (9, 2)])), ("b", shape(&[(7, 3), (9, 3)])), ("c", shape(&[(4, 2)]))];
    for (name, hours) in &shapes {
        let id = uid(&t.insert(mgr, "MarketingContact", json!({"email": format!("{name}@bh.test")})).await);
        t.exec(&format!("update e_marketing_contact set open_hours = '{hours}'::jsonb where tenant_id = $1 and id = $2"), Some(id)).await;
    }
    let bh = at_domain(t, mgr, "bh.test").await;
    let mut v = campaign("Best", &bh);
    v["send_time"] = json!("Best Hour");
    let b = uid(&t.insert(mgr, "EmailCampaign", v).await);
    t.k.submit(mgr, "EmailCampaign", b, None).await.expect("submit");
    let schedule = Utc::now() - Duration::minutes(1);
    t.exec(&format!("update e_email_campaign set schedule_at = '{}' where tenant_id = $1 and id = '{b}' and $2::uuid is null", schedule.to_rfc3339()), None)
        .await;
    t.maint().await;
    let next = |hour: u32| {
        let d = schedule.date_naive().and_hms_opt(hour, 0, 0).unwrap().and_utc();
        if d < schedule { d + Duration::days(1) } else { d }
    };
    for (name, want) in [("a", Some(next(20))), ("b", Some(next(7))), ("c", None)] {
        let row = &t.list("CampaignRecipient", json!({"campaign": b.to_string(), "email": format!("{name}@bh.test")})).await[0];
        let got: Option<DateTime<Utc>> = row["send_after"].as_str().map(|s| s.parse().unwrap());
        assert_eq!(got.map(|g| g.timestamp()), want.map(|w| w.timestamp()), "{name}: {row:?}");
    }

    // a_day_with_a_missing_hour_still_sends: Berlin, the evening before the spring change, 02:30 by the workspace's clock
    let ber = uid(&t.insert(mgr, "MarketingContact", json!({"email": "ber@dst.test"})).await);
    t.update(mgr, "MarketingContact", ber, json!({"time_zone": "Europe/Berlin"})).await;
    let dst = at_domain(t, mgr, "dst.test").await;
    let mut v = campaign("Night", &dst);
    v["send_time"] = json!("Local Time");
    let n = uid(&t.insert(mgr, "EmailCampaign", v).await);
    t.k.submit(mgr, "EmailCampaign", n, None).await.expect("submit");
    t.exec(&format!("update e_email_campaign set schedule_at = '2026-03-28T02:30:00Z' where tenant_id = $1 and id = '{n}' and $2::uuid is null"), None).await;
    t.maint().await;
    let row = &t.list("CampaignRecipient", json!({"campaign": n.to_string()})).await[0];
    let at: DateTime<Utc> = row["send_after"].as_str().unwrap().parse().unwrap();
    let start = Utc.with_ymd_and_hms(2026, 3, 28, 2, 30, 0).unwrap();
    assert!(at > start && at - start <= Duration::hours(25), "{at}");

    // erasure_blanks_zone_and_hours
    let eve = uid(&t.insert(mgr, "MarketingContact", json!({"email": "eve@er.test", "time_zone": "Asia/Tokyo"})).await);
    t.exec(&format!("update e_marketing_contact set open_hours = '{}'::jsonb where tenant_id = $1 and id = $2", shape(&[(3, 3)])), Some(eve)).await;
    t.k.erase_personal_data(&t.admin, "eve@er.test", "her request").await.expect("erasure");
    let gone = t.get("MarketingContact", eve).await;
    assert!(gone["time_zone"].is_null() && gone["open_hours"].is_null(), "{gone:?}");

    // the_signup_form_takes_a_zone
    let form = uid(&t.insert(mgr, "SubscriptionForm", json!({"form_name": "Zones"})).await);
    t.site("POST", &format!("/subscribe/{form}"), "email=zed%40sf.test&time_zone=Asia%2FTokyo").await;
    t.site("POST", &format!("/subscribe/{form}"), "email=yan%40sf.test&time_zone=..%2F..%2Fetc").await;
    assert_eq!(t.contact("zed@sf.test").await["time_zone"], json!("Asia/Tokyo"));
    assert!(t.contact("yan@sf.test").await["time_zone"].is_null(), "an unknown zone is ignored and the signup still succeeds");
}

/// K0-6 and K0-7: a segment's preview stores nothing, and a rule reads only what its caller may read.
async fn segments_k0(t: &T, mgr: &Ctx) {
    // ───── K0-6 a_reader_previews_without_changing_the_segment ─────
    let reader = t
        .person("reader@acme.test", "Segment Reader", json!([{"entity": "MarketingSegment", "read": true}, {"entity": "MarketingContact", "read": true}]))
        .await;
    let everyone = uid(&t.insert(mgr, "MarketingSegment", json!({"segment_name": "Everyone", "match_type": "All", "rules": []})).await);
    let p = t.action(&reader, "MarketingSegment", everyone, "preview", json!({})).await;
    assert_eq!((p["contact_count"].as_i64(), p["mailable_count"].as_i64()), (Some(2), Some(2)), "{p}");
    assert_eq!(p["sample"].as_array().unwrap().len(), 2);
    let stored = t.get("MarketingSegment", everyone).await;
    assert!(stored["contact_count"].is_null() && stored["counted_at"].is_null(), "a preview stores no count: {stored:?}");
    // A saved query is previewed from its rows as they are now; its membership and schedule stay as they were.
    let query = uid(&t
        .insert(
            &t.admin,
            "MarketingSegment",
            json!({"segment_name": "All by query", "source": "Query", "query": {"entity": "MarketingContact", "filters": {}}, "refresh_minutes": 0}),
        )
        .await);
    let p = t.action(&reader, "MarketingSegment", query, "preview", json!({})).await;
    assert_eq!(p["contact_count"].as_i64(), Some(2), "{p}");
    let members = "select count(*) from campaigns_segment_member where tenant_id = $1 and segment_id = $2";
    assert_eq!(t.scalar::<i64>(members, Some(query)).await, 0, "a preview does not work out the membership");
    assert!(t.get("MarketingSegment", query).await["refreshed_at"].is_null());
    // Counting again is the same answer and still changes nothing (it runs in a read-only transaction).
    let again = t.action(&reader, "MarketingSegment", query, "preview", json!({})).await;
    assert_eq!(again["contact_count"], p["contact_count"]);
    // Whoever writes the segment stores its counts and membership; a reader cannot.
    refused(t.k.run_action(&reader, "MarketingSegment", query, "refresh", json!({})).await);
    let done = t.action(mgr, "MarketingSegment", query, "refresh", json!({})).await;
    assert_eq!((done["entered"].as_i64(), done["contact_count"].as_i64()), (Some(2), Some(2)), "{done}");
    assert_eq!(t.scalar::<i64>(members, Some(query)).await, 2);
    let stored = t.get("MarketingSegment", query).await;
    assert_eq!(stored["contact_count"], json!(2));
    assert!(!stored["counted_at"].is_null() && !stored["refreshed_at"].is_null(), "{stored:?}");
    // The schedule stores the counts too.
    t.exec("update e_marketing_segment set refresh_minutes = 5, contact_count = null, counted_at = null, refreshed_at = now() - interval '1 hour' where tenant_id = $1 and id = $2", Some(everyone)).await;
    t.maint().await;
    assert_eq!(t.get("MarketingSegment", everyone).await["contact_count"], json!(2));

    // ───── K0-7: caller-chosen fields pass the caller's own right to read ─────
    let fields = |extra: Value| {
        let mut f = vec![
            json!({"name": "title", "type": "data", "required": true}),
            json!({"name": "email", "type": "email"}),
            json!({"name": "tier", "type": "data"}),
        ];
        f.extend(extra.as_array().unwrap().iter().cloned());
        f
    };
    for (name, extra) in [
        ("XPerson", json!([{"name": "secret", "type": "data", "perm_group": "vip"}])),
        (
            "XOrder",
            json!([{"name": "amount", "type": "int", "perm_group": "vip"}, {"name": "status", "type": "data", "perm_group": "vip"},
                          {"name": "placed", "type": "date", "perm_group": "vip"}]),
        ),
    ] {
        let entity = json!({"name": name, "label": name, "kind": "master", "title_field": "title", "fields": fields(extra)});
        let custom: ferrum_kernel::customize::NewCustomization =
            serde_json::from_value(json!({"entity": name, "op": {"op": "define_entity", "entity": entity}})).unwrap();
        t.k.batch_customizations(&t.admin, vec![custom], false).await.map_err(|(_, e)| e).expect("the entity");
    }
    let admin = t.reload(&t.admin).await;
    let builder = t
        .person(
            "builder@acme.test",
            "Segment Builder",
            json!([{"entity": "MarketingSegment", "read": true, "write": true, "create": true}, {"entity": "MarketingContact", "read": true},
                   {"entity": "XPerson", "read": true}, {"entity": "XOrder", "read": true}]),
        )
        .await;
    let blind = t
        .person(
            "blind@acme.test",
            "Segment Writer",
            json!([{"entity": "MarketingSegment", "read": true, "write": true, "create": true}, {"entity": "MarketingContact", "read": true}]),
        )
        .await;
    let seg = |name: &str, rule: Value| json!({"segment_name": name, "match_type": "All", "rules": [rule]});
    let record =
        |entity: &str, field: &str| json!({"rule_type": "Record Field", "entity_name": entity, "field_name": field, "operator": "Equals", "value": "gold"});
    let related = |extra: Value| {
        let mut r = json!({"rule_type": "Related Records", "entity_name": "XOrder", "link_field": "email", "operator": "Greater Than", "value": "0"});
        for (k, v) in extra.as_object().unwrap() {
            r[k] = v.clone();
        }
        r
    };
    // a_segment_refuses_a_rule_on_a_field_the_caller_cannot_read: saving, and counting rules being edited
    refused(t.k.insert(&builder, "MarketingSegment", obj(seg("Secret", record("XPerson", "secret")))).await);
    let rules = |rule: Value| json!({"match_type": "All", "rules": [rule]});
    refused(t.k.run_action(&builder, "MarketingSegment", everyone, "count", rules(record("XPerson", "secret"))).await);
    for hidden in [
        related(json!({"aggregate": "Sum", "measure_field": "amount"})),
        related(json!({"match_field": "status", "match_value": "paid"})),
        related(json!({"date_field": "placed", "within_days": 30})),
    ] {
        refused(t.k.insert(&builder, "MarketingSegment", obj(seg("Hidden related", hidden.clone()))).await);
        refused(t.k.run_action(&builder, "MarketingSegment", everyone, "count", rules(hidden)).await);
    }
    // a field the caller may read still works, and so does the whole of it for someone who may read it all
    t.insert(&builder, "MarketingSegment", seg("Tier", record("XPerson", "tier"))).await;
    t.action(&builder, "MarketingSegment", everyone, "count", rules(related(json!({})))).await;
    let secret = uid(&t.insert(&admin, "MarketingSegment", seg("Secret by admin", record("XPerson", "secret"))).await);
    // an entity the caller may not read at all is as closed as a field
    refused(t.k.insert(&blind, "MarketingSegment", obj(seg("Tier", record("XPerson", "tier")))).await);
    refused(t.k.run_action(&blind, "MarketingSegment", everyone, "count", rules(related(json!({})))).await);
    // a_stored_segment_previews_only_what_the_caller_may_read: someone else's rule is no way to ask about a hidden field
    refused(t.k.run_action(&builder, "MarketingSegment", secret, "preview", json!({})).await);
    t.action(&admin, "MarketingSegment", secret, "preview", json!({})).await;
    // the sample names only columns the caller may read (none of a contact's is hidden today: the whole sample shows)
    let p = t.action(&builder, "MarketingSegment", everyone, "preview", json!({})).await;
    assert_eq!(p["sample"][0]["email"], json!("asha@x.test"));
    let _ = (Uuid::nil(), mgr);
}

fn headers(h: &[(&str, &str)]) -> std::collections::BTreeMap<String, String> {
    h.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// A connection made from the description the package offers, with a test secret.
async fn take_up(t: &T, name: &str, secret: &str) -> Uuid {
    let package = ferrum_app_campaigns::packages().unwrap().into_iter().find(|p| p.name() == "campaigns").unwrap();
    let offer = package.manifest.connections.iter().find(|c| c["name"] == json!(name)).unwrap().clone();
    let input: ferrum_kernel::connections::ConnectionInput = serde_json::from_value(
        json!({"name": name, "label": name, "description": offer["description"], "secrets": {"authorization": secret}, "enabled": true}),
    )
    .unwrap();
    t.k.save_connection_def(&t.admin, None, &input).await.expect("the connection")
}

async fn jobs(t: &T) {
    while t.k.run_jobs_once(4).await.unwrap() > 0 {}
}

async fn events(t: &T, email: &str) -> Vec<Doc> {
    t.list("DeliveryEvent", json!({"email": email})).await
}

/// campaigns-comms: Campaigns makes its mail through Mail's operation, asks Mail about the sending account and hears
/// the outcome as Mail's event. Returns a recipient that was Sent, with the Message-ID Mail gave its email.
async fn mail_through_mail(t: &T, mgr: &Ctx, smtp_port: u16) -> (Uuid, String) {
    let sys = Ctx::system(t.tenant, t.admin.schema.clone());
    let in_a = at_domain(t, mgr, "ma.test").await;
    people(t, mgr, "ma.test", 2).await;
    // a_campaign_mail_is_made_once_by_mails_create
    let (a, to) = t.send(mgr, campaign("Mail A", &in_a)).await;
    assert_eq!(to, ["p00@ma.test", "p01@ma.test"]);
    let made = |a: Uuid| {
        let t = t;
        async move {
            let rows = t.list("CampaignRecipient", json!({"campaign": a.to_string()})).await;
            let mut ids: Vec<Uuid> = rows.iter().filter_map(|r| r["communication"].as_str().and_then(|c| c.parse().ok())).collect();
            ids.sort();
            ids
        }
    };
    let first = made(a).await;
    assert_eq!(first.len(), 2, "one mail per recipient");
    let one = t.get("Communication", first[0]).await;
    assert_eq!(one["purpose"], json!("Marketing"), "{one:?}");
    assert!(one["headers"].to_string().contains("List-Unsubscribe"), "{one:?}");
    // the same recipient handed over again (its claim undone) is given the same mail, and no second one is made
    let r0 = t.recipient_of(a, "p00@ma.test").await;
    let was = t.get("CampaignRecipient", r0).await["communication"].clone();
    t.exec("update e_campaign_recipient set status = 'Pending', communication = null, queued_at = null where tenant_id = $1 and id = $2", Some(r0)).await;
    t.maint().await;
    assert_eq!(t.get("CampaignRecipient", r0).await["communication"], was, "the key campaign:{{recipient}} answers the first mail");
    assert_eq!(made(a).await, first, "still two mails");
    // a_settled_mail_moves_its_recipient_once: Mail sends, and its event moves each recipient
    t.drain().await;
    jobs(t).await;
    t.drain().await;
    for email in ["p00@ma.test", "p01@ma.test"] {
        let r = t.get("CampaignRecipient", t.recipient_of(a, email).await).await;
        assert_eq!(r["status"], json!("Sent"), "{r:?}");
        assert!(r["sent_at"].is_string(), "{r:?}");
    }
    let mid: Option<String> = t.scalar("select message_id from e_campaign_recipient where tenant_id = $1 and id = $2", Some(r0)).await;
    let mid = mid.expect("the Message-ID Mail gave the email");
    // a mail that never reaches Sent here: two recipients queued, their events delivered by hand
    people(t, mgr, "mb.test", 2).await;
    let b2 = {
        let aud = at_domain(t, mgr, "mb.test").await;
        let c = uid(&t.insert(mgr, "EmailCampaign", campaign("Mail B", &aud)).await);
        t.k.submit(mgr, "EmailCampaign", c, None).await.expect("submitted");
        t.maint().await;
        c
    };
    let settle = |communication: Uuid, status: &str, error: Option<&str>, event: i64| {
        let sys = sys.clone();
        let k = t.k.clone();
        let payload = json!({"communication": communication.to_string(), "status": status, "message_id": "<m@x>", "error": error, "reference_entity": null, "reference_id": null});
        async move { ferrum_app_campaigns::settle_mail(&k, &sys, event, &payload).await.expect("settled") }
    };
    let queued = |c: Uuid, email: &str| {
        let email = email.to_string();
        async move { t.list("CampaignRecipient", json!({"campaign": c.to_string(), "email": email})).await.remove(0) }
    };
    let (rb0, rb1) = (queued(b2, "p00@mb.test").await, queued(b2, "p01@mb.test").await);
    assert_eq!((rb0["status"].clone(), rb1["status"].clone()), (json!("Queued"), json!("Queued")), "{rb0:?}");
    let (comm0, comm1) = (rb0["communication"].as_str().unwrap().parse::<Uuid>().unwrap(), rb1["communication"].as_str().unwrap().parse::<Uuid>().unwrap());
    settle(comm0, "Failed", Some("550 5.1.1 user unknown"), 9_100_001).await;
    let v1 = queued(b2, "p00@mb.test").await;
    assert_eq!((v1["status"].clone(), v1["error"].clone()), (json!("Failed"), json!("550 5.1.1 user unknown")), "{v1:?}");
    settle(comm0, "Failed", Some("550 5.1.1 user unknown"), 9_100_001).await;
    assert_eq!(queued(b2, "p00@mb.test").await["version"], v1["version"], "the same event again changes nothing");
    assert_eq!(t.contact("p00@mb.test").await["consent_status"], json!("Bounced"), "an unknown mailbox is a hard bounce");
    let sup: i64 = t.scalar("select count(*) from e_email_suppression where tenant_id = $1 and email = 'p00@mb.test' and $2::uuid is null", None).await;
    assert_eq!(sup, 1);
    // a mail Mail withheld is Skipped, with why
    settle(comm1, "Withheld", None, 9_100_002).await;
    let w = queued(b2, "p01@mb.test").await;
    assert_eq!(w["status"], json!("Skipped"), "{w:?}");
    assert_eq!(w["skip_reason"], json!("Mail withheld it: consent withdrawn or processing restricted"));
    // an_account_that_cannot_send_refuses_the_campaign
    let off = uid(&t
        .insert(
            &t.admin,
            "EmailAccount",
            json!({"account_name": "Off", "email_address": "off@off.test", "smtp_host": "127.0.0.1", "smtp_port": smtp_port, "smtp_security": "None", "enable_outgoing": false}),
        )
        .await);
    let c = uid(&t.insert(mgr, "EmailCampaign", json!({"campaign_name": "Off", "subject": "Hi", "content": "<p>Hi</p>", "email_account": off.to_string(), "audience": at_domain(t, mgr, "ma.test").await})).await);
    let refusal = format!("{:?}", t.k.submit(mgr, "EmailCampaign", c, None).await.expect_err("an account that cannot send"));
    assert!(refusal.contains("email_account"), "{refusal}");
    // with no account named and no default one: the old words
    let marketing = uid(&t.list("EmailAccount", json!({"account_name": "Marketing"})).await[0]);
    t.update(&t.admin, "EmailAccount", marketing, json!({"default_outgoing": false})).await;
    let c2 = uid(&t
        .insert(mgr, "EmailCampaign", json!({"campaign_name": "None", "subject": "Hi", "content": "<p>Hi</p>", "audience": at_domain(t, mgr, "ma.test").await}))
        .await);
    let refusal = format!("{:?}", t.k.submit(mgr, "EmailCampaign", c2, None).await.expect_err("no account"));
    assert!(refusal.contains("set up an outgoing email account"), "{refusal}");
    t.update(&t.admin, "EmailAccount", marketing, json!({"default_outgoing": true})).await;
    // warm_up_counts_by_the_stored_domain: two a day, three people
    let warm = uid(&t
        .insert(
            &t.admin,
            "EmailAccount",
            json!({"account_name": "Warm", "email_address": "hello@warm.test", "smtp_host": "127.0.0.1", "smtp_port": smtp_port, "smtp_security": "None"}),
        )
        .await);
    t.insert(mgr, "SendingDomain", json!({"domain": "warm.test", "warmup_start": chrono::Utc::now().date_naive().to_string(), "warmup_first_day": 2, "warmup_growth_percent": 100, "warmup_days": 10})).await;
    people(t, mgr, "wm.test", 3).await;
    let aud = at_domain(t, mgr, "wm.test").await;
    let (w, _) =
        t.send(mgr, json!({"campaign_name": "Warm", "subject": "Hi", "content": "<p>Hi</p>", "email_account": warm.to_string(), "audience": aud})).await;
    let rows = t.list("CampaignRecipient", json!({"campaign": w.to_string()})).await;
    let handed: Vec<&Doc> = rows.iter().filter(|r| !r["communication"].is_null()).collect();
    assert_eq!((handed.len(), rows.len()), (2, 3), "two went, the third waits for tomorrow");
    for r in handed {
        let d: Option<String> = t.scalar("select sending_domain from e_campaign_recipient where tenant_id = $1 and id = $2", Some(uid(r))).await;
        assert_eq!(d.as_deref(), Some("warm.test"));
    }
    (r0, mid)
}

/// campaigns-4: a provider's notices arrive through a connection described as data, once, and are applied once.
async fn provider_notices(t: &T, mgr: &Ctx, known: &(Uuid, String)) {
    const AUTH: &str = "Basic dXNlcjpwYXNzd29yZC0x";
    let conn = take_up(t, "postmark_bounces", AUTH).await;
    let ok = headers(&[("authorization", AUTH)]);
    let none = std::collections::BTreeMap::new();
    let notice = |kind: &str, id: i64, email: &str, what: &str| {
        json!({"RecordType": if kind == "SpamComplaint" { "SpamComplaint" } else { "Bounce" }, "ID": id, "Type": kind, "MessageID": format!("m-{id}"),
               "Email": email, "Description": what, "BouncedAt": "2026-11-20T10:00:00.1234567Z"})
        .to_string()
    };
    let post = |body: String| {
        let (k, ok, none) = (t.k.clone(), ok.clone(), none.clone());
        async move { k.connection_inbound(conn, &ok, &none, body.as_bytes()).await }
    };
    // a_postmark_hard_bounce_suppresses_the_address
    let hb = uid(&t.insert(mgr, "MarketingContact", json!({"email": "hb@x.test"})).await);
    let aud = at_domain(t, mgr, "x.test").await;
    let (campaign, _) = t.send(mgr, campaign("Provider", &aud)).await;
    let r = t.recipient_of(campaign, "hb@x.test").await;
    post(notice("HardBounce", 1, "hb@x.test", "The address does not exist")).await.expect("accepted");
    jobs(t).await;
    let e = events(t, "hb@x.test").await;
    assert_eq!(e.len(), 1, "{e:?}");
    assert_eq!((e[0]["kind"].clone(), e[0]["outcome"].clone()), (json!("hard"), json!("Applied")), "{:?}", e[0]);
    assert_eq!(t.get("MarketingContact", hb).await["consent_status"], json!("Bounced"));
    let sup: i64 = t
        .scalar("select count(*) from e_email_suppression where tenant_id = $1 and email = 'hb@x.test' and reason = 'Hard Bounce' and $2::uuid is null", None)
        .await;
    assert_eq!(sup, 1);
    assert_eq!(t.get("CampaignRecipient", r).await["bounce_type"], json!("Hard"));
    // a_postmark_complaint_marks_the_contact
    let cp = uid(&t.insert(mgr, "MarketingContact", json!({"email": "cp@x.test"})).await);
    post(notice("SpamComplaint", 2, "cp@x.test", "Spam")).await.expect("accepted");
    jobs(t).await;
    assert_eq!(t.get("MarketingContact", cp).await["consent_status"], json!("Complained"));
    // a_soft_bounce_counts_and_suppresses_at_the_limit (the workspace's limit is 3)
    let sb = uid(&t.insert(mgr, "MarketingContact", json!({"email": "sb@x.test"})).await);
    for (n, want) in [(10, 1), (11, 2)] {
        post(notice("SoftBounce", n, "sb@x.test", "Mailbox full")).await.expect("accepted");
        jobs(t).await;
        assert_eq!(t.get("MarketingContact", sb).await["soft_bounce_count"], json!(want));
    }
    post(notice("SoftBounce", 12, "sb@x.test", "Mailbox full")).await.expect("accepted");
    jobs(t).await;
    assert_eq!(t.get("MarketingContact", sb).await["consent_status"], json!("Bounced"));
    // a_notice_delivered_twice_is_applied_once, two_notices_with_one_event_id_make_one_event
    let body = notice("SoftBounce", 20, "twice@x.test", "Mailbox full");
    let twice = uid(&t.insert(mgr, "MarketingContact", json!({"email": "twice@x.test"})).await);
    post(body.clone()).await.expect("accepted");
    assert!(post(body).await.is_err(), "the same body again is a replay");
    post(notice("SoftBounce", 20, "twice@x.test", "Another description")).await.expect("another body, the same provider id");
    jobs(t).await;
    assert_eq!(events(t, "twice@x.test").await.len(), 1);
    assert_eq!(t.get("MarketingContact", twice).await["soft_bounce_count"], json!(1), "counted once");
    t.insert(mgr, "MarketingContact", json!({"email": "race@x.test"})).await;
    post(notice("SoftBounce", 21, "race@x.test", "first")).await.expect("accepted");
    post(notice("SoftBounce", 21, "race@x.test", "second")).await.expect("another body, the same provider id");
    let (a, b) = tokio::join!(t.k.run_jobs_once(1), t.k.run_jobs_once(1));
    a.unwrap();
    b.unwrap();
    jobs(t).await;
    assert_eq!(events(t, "race@x.test").await.len(), 1);
    // a_notice_finds_its_recipient_by_message_id: the notice names another address, only the Message-ID Mail gave the email finds it
    let (mailed_to, message_id) = known;
    let by_id = json!({"RecordType": "Bounce", "ID": 60, "Type": "SoftBounce", "MessageID": message_id, "Email": "unrelated@x.test", "Description": "Mailbox full",
                       "BouncedAt": "2026-11-20T10:00:00Z"});
    post(by_id.to_string()).await.expect("accepted");
    jobs(t).await;
    assert_eq!(t.get("CampaignRecipient", *mailed_to).await["bounce_type"], json!("Soft"), "found by the stored Message-ID");
    // a_wrong_secret_is_refused_like_any_other
    let bad =
        t.k.connection_inbound(conn, &headers(&[("authorization", "Basic wrong")]), &none, notice("HardBounce", 31, "no@x.test", "x").as_bytes())
            .await
            .unwrap_err()
            .to_string();
    let missing = t.k.connection_inbound(conn, &none, &none, notice("HardBounce", 32, "no@x.test", "x").as_bytes()).await.unwrap_err().to_string();
    assert_eq!(bad, missing, "every refusal reads the same");
    jobs(t).await;
    assert!(events(t, "no@x.test").await.is_empty(), "a refused call leaves nothing");
    // an_unknown_type_is_kept_and_ignored
    let un = uid(&t.insert(mgr, "MarketingContact", json!({"email": "un@x.test"})).await);
    post(notice("AutoResponder", 40, "un@x.test", "Out of office")).await.expect("accepted");
    jobs(t).await;
    assert_eq!(events(t, "un@x.test").await[0]["outcome"], json!("Ignored"));
    assert_eq!(t.get("MarketingContact", un).await["consent_status"], json!("Subscribed"));
    // a_bounce_for_an_address_never_mailed_still_suppresses
    post(notice("HardBounce", 50, "ghost@y.test", "x")).await.expect("accepted");
    jobs(t).await;
    let g = &events(t, "ghost@y.test").await[0];
    assert!(g["outcome"] == json!("Applied") && g["recipient"].is_null(), "{g:?}");
    let sup: i64 = t.scalar("select count(*) from e_email_suppression where tenant_id = $1 and email = 'ghost@y.test' and $2::uuid is null", None).await;
    assert_eq!(sup, 1);
    // a_sparkpost_batch_is_mapped_item_by_item
    let spark = take_up(t, "sparkpost_bounces", AUTH).await;
    for e in ["sp1@z.test", "sp2@z.test", "sp3@z.test"] {
        t.insert(mgr, "MarketingContact", json!({"email": e})).await;
    }
    let ev = |kind: &str, class: &str, id: &str, to: &str| json!({"msys": {"message_event": {"type": kind, "bounce_class": class, "rcpt_to": to, "message_id": format!("sp-{id}"), "event_id": id, "raw_reason": "x"}}});
    let batch = json!([ev("bounce", "10", "e1", "sp1@z.test"), ev("spam_complaint", "", "e2", "sp2@z.test"), ev("bounce", "51", "e3", "sp3@z.test")]);
    t.k.connection_inbound(spark, &ok, &none, batch.to_string().as_bytes()).await.expect("accepted");
    jobs(t).await;
    let kinds: Vec<(String, String)> = {
        let mut v = Vec::new();
        for e in ["sp1@z.test", "sp2@z.test", "sp3@z.test"] {
            let d = &events(t, e).await[0];
            v.push((d["kind"].as_str().unwrap().to_string(), d["outcome"].as_str().unwrap().to_string()));
        }
        v
    };
    assert_eq!(kinds, [("hard".into(), "Applied".into()), ("complaint".into(), "Applied".into()), ("class:51".into(), "Ignored".into())]);
    // nobody_writes_a_delivery_event_by_hand
    let id = uid(&events(t, "hb@x.test").await[0]);
    refused(t.k.insert(mgr, "DeliveryEvent", obj(json!({"event_key": "by-hand", "email": "a@b.test", "kind": "hard"}))).await);
    refused(t.k.update(mgr, "DeliveryEvent", id, obj(json!({"outcome": "Ignored"})), None).await);
    refused(t.k.delete(mgr, "DeliveryEvent", id, None).await);
    refused(t.k.delete(&t.admin, "DeliveryEvent", id, None).await);
    // erasure_reaches_delivery_events
    t.k.erase_personal_data(&t.admin, "un@x.test", "his request").await.expect("erasure");
    assert!(events(t, "un@x.test").await.is_empty(), "no event keeps the erased address");
}

fn design(heading: &str, href: &str) -> Value {
    json!({"version": 1, "rows": [{"columns": [{"blocks": [
        {"type": "heading", "text": heading, "level": 1},
        {"type": "button", "label": "Read more", "href": href},
        {"type": "text", "html": "<p><a href=\"https://example.com/a\">A link</a></p>"}]}]}]})
}

/// campaigns-5: a design is the email's source and `content` is what it renders to.
async fn designs(t: &T, mgr: &Ctx) {
    people(t, mgr, "d.test", 2).await;
    let aud = at_domain(t, mgr, "d.test").await;
    // a_campaign_saved_with_a_design_gets_its_content
    let c = uid(&t
        .insert(
            mgr,
            "EmailCampaign",
            json!({"campaign_name": "Designed", "subject": "Hi", "design": design("Hello", "https://shop.test/sale"), "audience": aud}),
        )
        .await);
    let html = t.get("EmailCampaign", c).await["content"].as_str().unwrap().to_string();
    assert!(html.contains("Hello") && html.contains("https://shop.test/sale"), "{html}");
    t.update(mgr, "EmailCampaign", c, json!({"design": design("Changed", "https://shop.test/sale")})).await;
    assert!(t.get("EmailCampaign", c).await["content"].as_str().unwrap().contains("Changed"));
    t.update(mgr, "EmailCampaign", c, json!({"content": "<p>mine</p>"})).await;
    assert!(t.get("EmailCampaign", c).await["content"].as_str().unwrap().contains("Changed"), "the design wins over what is written beside it");
    t.update(mgr, "EmailCampaign", c, json!({"design": null, "content": "<p>mine</p>"})).await;
    assert_eq!(t.get("EmailCampaign", c).await["content"], json!("<p>mine</p>"), "without a design the content is as written");
    refused(t.k.update(mgr, "EmailCampaign", c, obj(json!({"design": {"version": 2, "rows": []}})), None).await);
    // a_designed_campaign_is_sent_like_any_other
    let (sent, to) =
        t.send(mgr, json!({"campaign_name": "Designed send", "subject": "Hi", "design": design("Hello", "https://shop.test/sale"), "audience": aud})).await;
    assert_eq!(to.len(), 2);
    let preview = t.action(mgr, "EmailCampaign", sent, "preview", json!({})).await;
    assert!(preview["html"].as_str().unwrap().contains("Hello"), "{preview}");
    let comm: Uuid = t
        .scalar(&format!("select communication from e_campaign_recipient where tenant_id = $1 and campaign = '{sent}' and communication is not null and $2::uuid is null limit 1"), None)
        .await;
    let body: String = t.scalar(&format!("select content from e_communication where tenant_id = $1 and id = '{comm}' and $2::uuid is null"), None).await;
    assert!(body.contains("/c/") && body.contains("/o/") && body.to_lowercase().contains("unsubscribe"), "a tracked link, the pixel and the footer: {body}");
    assert!(!body.contains("https://shop.test/sale"), "the button's address is the tracked one");
    // a_version_with_its_own_design
    let v = uid(&t
        .insert(
            mgr,
            "EmailCampaign",
            json!({"campaign_name": "Versions", "subject": "Hi", "content": "<p>a</p>", "audience": aud, "ab_test": true,
                   "variants": [{"subject": "A"}, {"subject": "B", "design": design("Version B", "https://shop.test/b")}]}),
        )
        .await);
    let b = t.get("EmailCampaign", v).await["variants"][1]["content"].as_str().unwrap().to_string();
    assert!(b.contains("Version B"), "{b}");
    let bad =
        t.k.insert(
            mgr,
            "EmailCampaign",
            obj(json!({"campaign_name": "Bad version", "subject": "Hi", "content": "<p>a</p>", "audience": aud, "ab_test": true,
            "variants": [{"subject": "A"}, {"subject": "B", "design": {"version": 2, "rows": []}}]})),
        )
        .await;
    refused(bad);
    // a_marketing_user_cannot_design_someone_elses_campaign
    let uma = t
        .person("drafter@acme.test", "Campaign Drafter", json!([{"entity": "EmailCampaign", "read": true, "write": true, "create": true, "if_owner": true}]))
        .await;
    hidden_or_refused(t.k.update(&uma, "EmailCampaign", c, obj(json!({"design": design("Mine", "https://shop.test/sale")})), None).await);
}

/// interapp: another app's one composed message to named people, once under a topic.
async fn one_issue(t: &T, mgr: &Ctx) {
    for e in ["in1@n.test", "in2@n.test", "in3@n.test"] {
        t.insert(mgr, "MarketingContact", json!({"email": e})).await;
    }
    let out = uid(&t.contact("in2@n.test").await);
    t.update(mgr, "MarketingContact", out, json!({"consent_status": "Unsubscribed"})).await;
    t.insert(mgr, "EmailSuppression", json!({"email": "in3@n.test", "reason": "Manual"})).await;
    let topic = uid(&t.insert(mgr, "MarketingTopic", json!({"topic_name": "Weekly", "category": "Promotional"})).await);
    let call = |key: &str, reference: &str, ctx: &Ctx| {
        let inv = Invocation::new(
            "campaigns.marketing_topic.send_issue",
            json!({"id": topic.to_string(), "params": {"reference": reference, "subject": "The week", "body": "Hello\n\nNews {{ x }}", "recipients": "in1@n.test\nin2@n.test, in3@n.test\nghost@n.test"}}),
        )
        .key(key);
        let (k, ctx) = (t.k.clone(), ctx.clone());
        async move { k.invoke(&ctx, inv).await }
    };
    let first = call("issue-1", "week-1", mgr).await.expect("sent");
    assert_eq!((first.result["accepted"].as_i64(), first.result["skipped"].as_i64()), (Some(1), Some(3)), "{:?}", first.result);
    // the same reference again, under another key, is not sent again
    let again = call("issue-2", "week-1", mgr).await.expect("answered");
    assert_eq!(again.result["campaign"], first.result["campaign"]);
    assert_eq!(again.result["repeated"], json!(true));
    let made: i64 =
        t.scalar("select count(*) from e_email_campaign where tenant_id = $1 and campaign_name like 'Issue Weekly:%' and $2::uuid is null", None).await;
    assert_eq!(made, 1);
    t.maint().await;
    let campaign = first.result["campaign"].as_str().unwrap().parse::<Uuid>().unwrap();
    assert_eq!(mailed(t, campaign).await, ["in1@n.test"], "only the one who may be mailed under the topic");
    let body: String = t
        .scalar(&format!("select c.content from e_campaign_recipient r join e_communication c on c.id = r.communication where r.tenant_id = $1 and r.campaign = '{campaign}' and $2::uuid is null"), None)
        .await;
    assert!(!body.contains("{{ x }}"), "text is never a template: {body}");
    // someone who may only read topics cannot send
    let reader = t.person("topics@acme.test", "Topic Reader", json!([{"entity": "MarketingTopic", "read": true}])).await;
    assert!(call("issue-3", "week-2", &reader).await.is_err());
    // a topic that is turned off is refused, and the reference stays free
    t.update(mgr, "MarketingTopic", topic, json!({"enabled": false})).await;
    assert!(call("issue-4", "week-3", mgr).await.is_err());
}

/// campaigns-7: the funnel says who is in each step now, and how many of them wait.
async fn the_funnel_says_who_is_in_each_step(t: &T, mgr: &Ctx) {
    let w = uid(&t.insert(mgr, "MarketingContact", json!({"email": "w@fn.test"})).await);
    let j = uid(&t
        .insert(
            mgr,
            "MarketingJourney",
            json!({"journey_name": "Funnel", "trigger_type": "Attribute Changed", "trigger_attribute": "stage",
                   "steps": [{"step_type": "Wait", "wait_amount": 2, "wait_unit": "Days"}, {"step_type": "Exit"}]}),
        )
        .await);
    t.action(mgr, "MarketingJourney", j, "activate", json!({})).await;
    t.update(mgr, "MarketingContact", w, json!({"attributes": {"stage": "new"}})).await;
    t.maint().await;
    let p: std::collections::HashMap<String, String> = [("journey".to_string(), j.to_string())].into();
    let report = ferrum_domain::reports::run(&t.k, mgr, "journey_funnel", &p).await.expect("the funnel");
    let rows = report["rows"].as_array().unwrap();
    assert_eq!((rows[0]["here"].as_i64(), rows[0]["waiting"].as_i64()), (Some(1), Some(1)), "{rows:?}");
    assert_eq!(rows[1]["here"].as_i64(), Some(0));
    let active: i64 = t.scalar(&format!("select count(*) from e_journey_enrollment where tenant_id = $1 and journey = '{j}' and status = 'Active' and current_step = 1 and $2::uuid is null"), None).await;
    assert_eq!(active, 1);
}

async fn engagements(t: &T, lead: Uuid) -> i64 {
    t.scalar(&format!("select count(*) from e_lead_engagement where tenant_id = $1 and lead = '{lead}' and $2::uuid is null"), None).await
}

async fn click_of(t: &T, recipient: Uuid, n: i32) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(&t.key().await).unwrap();
    mac.update(format!("click:{recipient}:{n}").as_bytes());
    format!("/c/{}.{n}.{}", recipient.simple(), hex::encode(&mac.finalize().into_bytes()[..16]))
}

async fn open_of(t: &T, recipient: Uuid) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(&t.key().await).unwrap();
    mac.update(format!("open:{recipient}").as_bytes());
    format!("/o/{}.{}.gif", recipient.simple(), hex::encode(&mac.finalize().into_bytes()[..16]))
}

/// CMP-T4: a journey an outside event started mails only an address that proved itself; a segment campaign is not asked.
async fn proven_addresses(t: &T, mgr: &Ctx) {
    // A made-up entity of the workspace's own: a person types an address into it, as a visitor's form would.
    let signup = json!({"name": "XSignup", "label": "Signup", "kind": "master", "title_field": "title", "fields": [
        {"name": "title", "type": "data", "required": true}, {"name": "email", "type": "email"}]});
    let custom: ferrum_kernel::customize::NewCustomization =
        serde_json::from_value(json!({"entity": "XSignup", "op": {"op": "define_entity", "entity": signup}})).unwrap();
    t.k.batch_customizations(&t.admin, vec![custom], false).await.map_err(|(_, e)| e).expect("the signup entity");
    let (admin, mgr) = (t.reload(&t.admin).await, t.reload(mgr).await);
    for e in ["eve@typed.test", "gus@typed.test", "imp@typed.test"] {
        t.insert(&mgr, "MarketingContact", json!({"email": e})).await;
    }
    let journey = uid(&t
        .insert(
            &mgr,
            "MarketingJourney",
            json!({"journey_name": "On signup", "trigger_type": "Record Event", "trigger_rule": 1,
                   "event_rules": [{"label": "Signup", "entity_name": "XSignup", "event": "Created", "person_field": "email"}],
                   "steps": [{"step_type": "Send Email", "subject": "Welcome", "content": "<p>Welcome</p>"}]}),
        )
        .await);
    t.action(&mgr, "MarketingJourney", journey, "activate", json!({})).await;
    let signed_up = |n: &str, email: &str| {
        let (admin, title, email) = (admin.clone(), n.to_string(), email.to_string());
        async move {
            t.insert(&admin, "XSignup", json!({"title": title, "email": email})).await;
            t.drain().await;
            t.maint().await;
        }
    };
    let recipient = |email: &str| {
        let email = email.to_string();
        async move { t.list("CampaignRecipient", json!({"journey": journey.to_string(), "email": email})).await }
    };
    let mails_to = |email: &str| {
        let sql = format!("select count(*) from e_communication where tenant_id = $1 and recipients = '{email}' and subject = 'Welcome' and $2::uuid is null");
        async move { t.scalar::<i64>(&sql, None).await }
    };
    // a_journey_never_mails_an_unproven_address
    signed_up("Eve", "eve@typed.test").await;
    let eve = recipient("eve@typed.test").await;
    assert_eq!(eve.len(), 1, "{eve:?}");
    assert_eq!(eve[0]["status"], json!("Skipped"), "{:?}", eve[0]);
    assert_eq!(eve[0]["skip_reason"], json!("this address has not proved itself"));
    assert!(eve[0]["communication"].is_null());
    assert_eq!(mails_to("eve@typed.test").await, 0, "nothing was made for her");
    // a_proven_address_is_mailed: the platform's own writers record it; the test sets it up
    t.exec("insert into proven_address (tenant_id, address, how) select $1, 'gus@typed.test', 'code_sign_in' where $2::uuid is null", None).await;
    signed_up("Gus", "gus@typed.test").await;
    assert_eq!(mails_to("gus@typed.test").await, 1);
    let gus = recipient("gus@typed.test").await;
    assert!(gus[0]["status"] == json!("Queued") || gus[0]["status"] == json!("Sent"), "{gus:?}");
    // a_confirmed_double_opt_in_is_mailed: a contact who answered the confirmation mail has proved the address
    let form = uid(&t.insert(&mgr, "SubscriptionForm", json!({"form_name": "Typed"})).await);
    t.site("POST", &format!("/subscribe/{form}"), "email=fay%40typed.test").await;
    t.drain().await;
    let html: String = t
        .scalar("select content from e_communication where tenant_id = $1 and recipients = 'fay@typed.test' and subject = 'Please confirm your subscription' and $2::uuid is null", None)
        .await;
    let path = regex::Regex::new(r"/confirm/[A-Za-z0-9.]+").unwrap().find(&html).expect("a confirmation link").as_str().to_string();
    t.site("GET", &path, "").await;
    t.site("POST", &path, "").await;
    let confirmed: bool = t
        .scalar("select address_confirmed_at is not null from e_marketing_contact where tenant_id = $1 and email = 'fay@typed.test' and $2::uuid is null", None)
        .await;
    assert!(confirmed, "answering our own mail proves the address");
    signed_up("Fay", "fay@typed.test").await;
    assert_eq!(mails_to("fay@typed.test").await, 1, "no proven_address row, and mailed");
    // a_segment_campaign_is_not_asked: its audience is the workspace's own
    let aud = at_domain(t, &mgr, "typed.test").await;
    let (_, to) = t.send(&mgr, campaign("To typed", &aud)).await;
    assert!(to.contains(&"imp@typed.test".to_string()) && to.contains(&"eve@typed.test".to_string()), "an unproven imported contact is handed over: {to:?}");
}

/// campaigns-8: a lead's first open and first click reach CRM through CRM's operation, once.
async fn told_to_crm(t: &T, mgr: &Ctx) {
    // CRM's operation (crm.lead.record_engagement, CRM 0.13) is on CRM's branch: against a CRM main that lacks it there is
    // nothing to tell. The section proves itself only once CRM 0.13 is on main; until then it says so and stops.
    let offered: bool = t.scalar("select to_regclass('e_lead_engagement') is not null and $1::uuid is not null and $2::uuid is null", None).await;
    if !offered {
        eprintln!("told_to_crm: CRM on main does not offer crm.lead.record_engagement yet: not proven");
        return;
    }
    let inr = &t.list("Currency", json!({"code": "INR"})).await[0];
    t.insert(&t.admin, "Company", json!({"company_name": "Acme Ltd", "abbr": "AC", "default_currency": inr["id"]})).await;
    let admin = t.reload(&t.admin).await;
    let company = uid(&t.list("Company", json!({})).await[0]);
    let lead =
        uid(&t.insert(&admin, "Lead", json!({"first_name": "Lia", "last_name": "Park", "email": "lia@crmtold.test", "company": company.to_string()})).await);
    let imp = uid(&t.insert(mgr, "AudienceImport", json!({"import_name": "Leads", "source": "Lead"})).await);
    t.action(mgr, "AudienceImport", imp, "run_import", json!({})).await;
    assert_eq!(t.contact("lia@crmtold.test").await["record_entity"], json!("Lead"));
    // a contact typed by hand with a lead's address is not a lead's contact
    t.insert(mgr, "MarketingContact", json!({"email": "hand@crmtold.test"})).await;
    let aud = at_domain(t, mgr, "crmtold.test").await;
    let (c, _) = t.send(mgr, campaign("Told", &aud)).await;
    let lia = t.recipient_of(c, "lia@crmtold.test").await;
    let hand = t.recipient_of(c, "hand@crmtold.test").await;
    // an_automatic_open_is_not_told
    t.site_ua("GET", &open_of(t, lia).await, "", "Mozilla/5.0").await;
    t.maint().await;
    assert_eq!(engagements(t, lead).await, 0);
    // an_open_is_told_once
    t.site_ua("GET", &open_of(t, lia).await, "", "Mozilla/5.0 (Macintosh) Test").await;
    t.site_ua("GET", &open_of(t, hand).await, "", "Mozilla/5.0 (Macintosh) Test").await;
    t.site("GET", &click_of(t, lia, 1).await, "").await;
    t.maint().await;
    let r = t.get("CampaignRecipient", lia).await;
    assert!(r["crm_open_told_at"].is_string() && r["crm_click_told_at"].is_string(), "{r:?}");
    assert_eq!(engagements(t, lead).await, 2, "one open and one click");
    t.maint().await;
    tokio::join!(t.maint(), t.maint());
    assert_eq!(engagements(t, lead).await, 2, "told once however many rounds run");
    let receipts: i64 =
        t.scalar("select count(*) from logic_effect where tenant_id = $1 and effect_key like 'campaigns:engage:%' and $2::uuid is null", None).await;
    assert_eq!(receipts, 2);
    // a_contact_that_is_not_a_lead_is_not_told
    assert!(t.get("CampaignRecipient", hand).await["crm_open_told_at"].is_null());
    // a_deleted_lead_is_marked_and_left
    let lia2 = uid(&t.insert(mgr, "MarketingContact", json!({"email": "lia2@crmtold.test"})).await);
    let gone =
        uid(&t.insert(&admin, "Lead", json!({"first_name": "Gone", "last_name": "Soon", "email": "gone@crmtold.test", "company": company.to_string()})).await);
    let gone_contact =
        uid(&t.insert(&admin, "MarketingContact", json!({"email": "gone@crmtold.test", "record_entity": "Lead", "record_id": gone.to_string()})).await);
    let (c2, _) = t.send(mgr, campaign("Told 2", &aud)).await;
    let gr = t.recipient_of(c2, "gone@crmtold.test").await;
    t.k.delete(&admin, "Lead", gone, None).await.expect("deleted");
    t.site_ua("GET", &open_of(t, gr).await, "", "Mozilla/5.0 (Macintosh) Test").await;
    t.maint().await;
    assert!(t.get("CampaignRecipient", gr).await["crm_open_told_at"].is_string(), "marked, so it is not asked for ever");
    let _ = (lia2, gone_contact);
}
