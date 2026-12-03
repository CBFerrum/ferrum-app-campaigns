# Changelog

## 0.9.1

A journey that an outside event started mails only an address that proved itself (CMP-T4): one that answered a code the platform sent (`Kernel::address_proven`) or this app's own double opt-in confirmation (`address_confirmed_at` on the contact, set once). Others are Skipped with "this address has not proved itself". Campaigns to segments and journeys a person or a schedule enrols into are not asked. Package `campaigns` 0.1.4 (one nullable hidden field).

## 0.9.0

Campaigns sends through Mail's operation and hears the outcome; it no longer reads Mail's mail or account tables. Needs Mail (`comms`) 0.14.0. Package `campaigns` 0.1.3 (two nullable hidden fields on a recipient, no backfill: a recipient Queued across the upgrade is settled by the event when its mail goes).

- Each email is made by `comms.communication.create` under the key `campaign:{recipient}`; a repeat answers the first mail.
- The sending account and whether it can send come from `comms.email_account.sender` (and `comms.email_account.list` for the default account).
- A recipient moves to Sent, Failed or Skipped when Mail says its mail settled (`comms.mail_settled`), once; a bounce notice finds its recipient by the stored Message-ID; the warm-up count uses the sending domain stored on the recipient.

## 0.8.1

The app now says what an agent's calls are (AG-4). A campaign and each of its recipient records are marked as mail that leaves the installation (submitting a campaign, creating a recipient); sending an issue, resuming a paused campaign, activating a journey, rotating the webhook secret, and changes to consent, suppression, topic subscriptions, sending limits and deliverability overrides stay a person's decision; stopping a campaign is destructive. The app's tables are listed as plain. Package `campaigns` 0.1.2. No code or database change.

## 0.8.0

Same platform and Mail as 0.7.0. Package `campaigns` 0.1.1 (new fields and one action; nullable, no backfill).

- **A segment's rules read only what the person who saves, counts or previews it may read** (K0-7): a "Record Field" or "Related Records" rule on an entity or field the caller cannot read is refused, as is a count of rules being edited; the sample leaves out columns the caller may not read. The test of the old suite that built such segments as a manager now gives the manager the right to read orders.
- **A segment's Preview stores nothing** (K0-6): it is a read-only question, so anyone who reads the segment may press it. A query segment is counted from its rows as they are. The new **Refresh** action (needs write) works the membership out and stores it with the counts; the scheduled refresh stores the counts too.
- **A journey email the platform refuses is Skipped at once**, with why, in the same transaction (before, it stayed Queued for a day and then Failed as "deleted"). Mail is a dev-dependency only.
- **Frequency cap** (Campaign Settings): at most N promotional emails per person within D days, for campaigns and journeys together. A campaign leaves the person out (Skipped, "frequency cap"); a journey step waits until the oldest counted email leaves the window. Operational topics are neither counted nor held back. The review says how many are at the cap.
- **A campaign pauses itself** when complaints or hard bounces pass a rate of what was sent, once enough has gone out (all three numbers in Campaign Settings; no rate is set by default, so nothing pauses until an administrator chooses). The maker is told through the platform's messages. **Resume** (needs submit) sends the rest, and the pause does not stop a resumed campaign again.
- **Each person's own send time**: a campaign can go at the same clock time in each person's time zone, or at the hour each opens most (a contact's `time_zone`, taken from the import and the signup form; the app counts human opens by hour). Everyone has it within a day.

- **Bounces and complaints from Postmark and SparkPost** arrive through two connections the package offers (descriptions, no provider in code): each notice becomes one Delivery Event, kept once and applied once through the code the signed webhook uses. Delivery Events are written by connections only; erasure reaches them.
- **An email's design** (`design` on a campaign and on a version): rows, columns and blocks checked strictly and turned into responsive HTML by `mrml` at every save; the content is what the design renders to. The campaign page has a drag-and-drop builder over it (keyboard: Alt+Up and Alt+Down move a block).
- **The journey canvas** (`/campaigns/j/{id}`): the steps drawn as a flow, edited with `+` on every line, with live counts per step (the funnel report gains "In Step Now").
- **A lead's first open and first click reach CRM** through `crm.lead.record_engagement` (CRM 0.13, `campaigns_crm` 0.2.0, `uses ^0.13`), told by the upkeep once each under the key `engage:{recipient}:open` or `:click`; only contacts that came from a lead; absent, and saying so in the log, where CRM does not offer it.
- **Every visible action has a contract and declared params.**
- **`campaigns.marketing_topic.send_issue`**: one composed message to named people, sent once under a topic (the operation Intranet's newsletter calls). It makes no contact and no consent: addresses that are not contacts, or may not be mailed under the topic, are counted as skipped. Segments gain a fixed `List` source for it.

Interface: a Paused status with its alert and Resume button, the send-time choice and the frequency-cap line on the review, a Time zone column in the import. Database: new nullable columns and an index on recipients (`contact`, `queued_at`).

## 0.7.0

Needs Ferrum 0.4.0 (apps' upkeep runs one workspace at a time, on whichever replica is free).

- **Upkeep is one workspace's.** `maintenance(k, tenant)` records delivery outcomes, moves journeys, sends campaigns and purges old bookkeeping for the workspace the platform hands it; the list of workspaces and the installation check are the platform's.
- **Needs Mail 0.27** (`comms: ">=0.27.0, <0.28"`), the Mail release that does the same.
- **A large query segment's background refresh and a campaign's send are no longer cut off at the limit meant for someone waiting** (they read with the report timeout; the segment preview keeps the statement timeout).

No database or interface change.

## 0.6.3

Needs Mail 0.26 (comms `>=0.26.0, <0.27`) and the same platform as 0.6.2. Interface unchanged. No database change. The suites run on today's Comms; Campaigns itself needed no code change.

## 0.6.2

Needs Mail 0.25 (comms `>=0.25.0, <0.26`) and the same platform as 0.6.1. Interface unchanged. Database change: the
package's SQL is one baseline, `001_campaigns.sql` (the journey events, segment members and attribution tables, and the
click's `utm` column, made where they belong; no installation was ever made from the old files: a development database
that applied them needs resetting). The suites run on today's Comms.

## 0.6.1

Needs the same platform as 0.6.0. No database change. Interface only, `ui/dist` rebuilt with Ferrum-Frontend `06bd1a2`.

* Setup's hint, the review and the names in Arabic and Hindi say the hourly limit is Campaign Settings', shared with
  journeys; they still said newsletters shared it.
* The results chart writes its hours as the workspace's clock has them in any browser, a daylight-saving change
  included.
* The two routes to the screens apps no longer have (`apps/:app/settings`, `x/:app/:page`) are gone.
* The page starts through the frontend's `mountApp`; the
  interface lint has no baseline file any more.

## 0.6.0

Needs Mail 0.24 (comms `>=0.24.0, <0.25`), which no longer sends newsletters.

* **The hourly sending limit is Campaigns' own setting**: Emails Per Hour in Campaign Settings (default 500), for campaigns and journeys together, under the same lock as before. It was Mail's `newsletter_hourly_limit`, shared with Mail's newsletters one way only: Campaigns counted newsletters and took the lock, newsletters counted only themselves and took none, so the two together could pass the limit. Mail 0.24 drops its newsletters (bulk mail to email groups is a campaign with the group in its audience), so Campaigns no longer reads Mail's settings or delivery table for the limit.

## 0.5.5

* **Works with Mail 0.23.** The range of Mail versions Campaigns accepts now includes 0.23 (Mail declares the services that render the meeting server's and the mail server's files from its vault); its suite was run against it. Nothing in Campaigns changes for it.

## 0.5.4

* **Works with Mail 0.22.** The range of Mail versions Campaigns accepts now includes 0.22 (Mail declares the settings it reads and keeps the meeting and mail servers' secrets in its own vault), which the Mail app already is; nothing in Campaigns changes for it.

## 0.5.3

* **Campaigns reads its secret fields with its own handle on the vault** (Campaign Settings' link signing key and its delivery webhook's secret), in the same transaction as before, instead of the platform's reader that any app could use, which is deprecated. It registers as itself (`hooks.app("campaigns", …)`) to be given that handle. Needs a platform with the vault's field reader (0.3.8 on the platform's main from cdec881). Links, unsubscribes and webhooks work as before; while the vault is closed they refuse plainly. No database or interface change.
* **Works with Mail 0.21.** The range of Mail versions Campaigns accepts now includes 0.21, which the Mail app already is; nothing in Campaigns changes for it.

## 0.5.2

* **Works with Mail 0.20.** The range of Mail versions Campaigns accepts now includes 0.20 (inbound headers, app sending with threading, inbound registrations); nothing in Campaigns changes.

## 0.5.1

* **Re-subscribing from the preference page follows the workspace's opt-in rule.** New setting Confirm Re-subscribing By Email (Campaign Settings, off by default, so nothing changes until an administrator turns it on). On: a person who left and saves their page as "subscribe again" is sent a confirmation email (subject and body are settings with built-in defaults) and becomes subscribed only when they confirm it, because a signed link in a forwarded mail would otherwise let someone else do it; an opt-out recorded in another app is lifted on the same confirmation; at most one such email in ten minutes. Off: as before, recorded as `re-subscription from the preference page`. Unsubscribing and narrowing topics are immediate either way.
* **A journey needs the consent of the channels its steps use**: a journey with only text or chat-app steps no longer needs the address's email consent (the number's own opt-out is the platform's); a journey with both enrolls whoever can be reached on either and skips the step of a channel they cannot be reached on. Email-only journeys behave as before.
* **The sending-domain warm-up counts journey emails** as well as campaign emails sent that day from the domain. (Journeys themselves are not held back by the warm-up.)

## 0.5.0

Closes the marketing gap report's first tier for Campaigns (MK-47, 48, 50, 70, 71, 77, 78, 79, 81, 84, 85, 86 and their neighbours).

* **Topics and a preference page.** A workspace defines topics (name, description, in by default or not, promotional or operational); a contact's own choice for one is a Topic Subscription with when, how and where it was made. The signed unsubscribe link opens the person's page (topics to tick and "stop everything") when the workspace has topics, saved without a sign-in; without topics it asks what it asked before. A campaign or a journey's email step may name a topic. "Stop everything" is the platform's marketing opt-out of the address, one fact every app reads: an opt-out recorded elsewhere in the workspace now counts here too, and a person who opts back in on their page is opted back in there. An operational topic's mail reaches people whatever their marketing choice, until they untick it; the one-click request stays "everything" and also leaves the operational topic it came from. A signup form may be for a topic: its confirmation is asked for that topic. Existing contacts keep their status and are in every topic that is in by default.
* **Text and chat-app messages** from campaigns (channel) and journeys (Send Message), through the platform's message templates and channel connections: per-number opt-outs and stop words, quiet hours and hourly limits are the platform's; delivery states are read back from its log. Contacts have a phone number.
* **Journeys on record events** of any entity (event rules: entity, event, condition in the platform's expressions with `old` and `links`, the field naming the person): Record Event trigger, Wait For Event, Branch on Event Happened or Record Condition, a goal event, waits in minutes, re-entry after a number of hours. Once per person, journey and entry rule; a person who opts out, or is erased, leaves every journey at once. Emails show the record that started the journey as `record`.
* **Segments from any data**: a field of the contact or the record it came from; a count, sum or latest date of records that name the person (in a period, with a condition); a saved query whose column names the person. Worked out when used and on a schedule, with entries and exits recorded.
* **Revenue**: submitted sales orders (or invoices, a setting) credited to the last click (or open, a setting) within a window, once per order; totals on campaigns and journeys and the Revenue From Email report by message and link. Campaigns may add tracking parameters to links; they are kept on the click.
* **Deliverability**: Sending Domains with the Mail app's DNS check and alignment, a warm-up that limits a new domain's daily volume, a seed list, and the refusal of a promotional campaign from a domain that failed its check unless an administrator overrides it with a reason.

## 0.4.9

Works with Mail, Chat and Calendar 0.18 and 0.19 too. Comms 0.18 (Calendar: sharing with groups, CalDAV per calendar, subscriptions, rooms) only adds to what Campaigns uses, and the next release, the Mail composer on the shared editor, does not touch it either, so the requirement is now `>=0.13.1, <0.20`. Nothing else changes.

## 0.4.8

Works with Mail, Chat and Calendar 0.17 too (several calendars and sharing). It only adds to what Campaigns uses, so the requirement is now `>=0.13.1, <0.18`. Nothing else changes.

## 0.4.7

Works with Mail, Chat and Calendar 0.16 too (Calendar's release: repeating events right across daylight saving, more views, working hours). It only adds to what Campaigns uses, so the requirement is now `>=0.13.1, <0.17`. Nothing else changes.

## 0.4.6

Works with Mail, Chat and Calendar 0.14 and 0.15 too. Both only add to what Campaigns uses (0.14: mail handled on the server with nobody's tab open; 0.15: meetings other apps can make), so the requirement is now `>=0.13.1, <0.16`. A build with Comms 0.15.0 compiles and the platform's check that compiled apps fit together passes; nothing else changes.

## 0.4.5

Rebuilt with Ferrum-Frontend 9e7190c, the design system as tuned after the landed build was reviewed. The left menu's icons are chosen so that none repeats on more than three rows and each fits its row; their drawings load beside the first page instead of inside it, so the page starts lighter; a row that scrolls sideways fades at the edge where there is more, in every browser and with reduced motion; a printed record leaves out empty fields and keeps its totals with the table; menus and popovers sit inside the page's landmarks for assistive technology; a selection bar folds what does not fit into More on a narrow screen. Nothing else changes.

## 0.4.4

Every campaign and journey email now carries List-Unsubscribe with the recipient's own signed link and List-Unsubscribe-Post (one-click, RFC 8058), which mail providers ask of bulk senders. Confirmation requests and test sends do not carry them. Needs Mail 0.13.1 or later (the requirement is now `>=0.13.1, <0.14`).

## 0.4.3

The interface follows the upgraded design system, rebuilt with Ferrum-Frontend 76c4fad. Text uses the kit's type roles (nothing under 12px) and controls its height tokens; loading shows skeletons shaped like what is coming; empty, no matches, denied, offline and failed are told apart; status colours come from stored state ids. The interface check now runs the UI lint against an empty baseline.

## 0.4.2

Works with Mail, Chat and Calendar 0.12 too, whose meetings' transcripts are part of personal-data requests; nothing Campaigns uses changed.

## 0.4.1

Requires Mail, Chat and Calendar 0.11, whose communications carry the purpose 0.4.0 marks its mail with.

## 0.4.0

One record of consent for every app (Ferrum's closure review, FEO-015).

- An unsubscribe or a complaint records the person's withdrawal of consent to marketing with the platform (Kernel::record_consent), and confirming a subscription they asked for records their consent; a list imported as subscribed records nothing, so it overrides no withdrawal heard elsewhere.
- Before a campaign or a journey hands an email to Mail, it asks the platform's one decision for marketing (consent withdrawn in any app, or processing restricted), and marks the email Marketing, so Mail asks again as it sends. The double opt-in confirmation and test sends are transactional.

## 0.3.16

The reports it defines in code (their titles and parameters) have names in Arabic and Hindi too, with its models' and manifest's (373 each in ui/src/locales/names). Translated by the model, to be reviewed by native speakers.

## 0.3.15

Rebuilt with Ferrum-Frontend 43d7779: the names of its models, fields and manifest in Arabic and Hindi (368 each in ui/src/locales/names, which the platform serves to every page of the workspace, so a record's labels, the launcher and the bar read in the person's language), and the sentences its pages still showed in English (split around a link or a figure, built in code from a template or word by word) whole and translated (618 words each in ui/src/locales). Translated by the model, to be reviewed by native speakers.

## 0.3.14

Rebuilt with Ferrum-Frontend 046a3a2: the sentences its pages built in code (counts, dates, what a toast or a screen reader says) go through t() too, as whole sentences where code chose a word, and carry built-in Arabic and Hindi (560 words each in ui/src/locales, translated by the model and to be reviewed by native speakers).

## 0.3.13

The assistant knows what its records mean in its pages (contributes.shell.assistant): their states, what counts and where figures come from, with questions it suggests asking there.

## 0.3.12

Rebuilt with Ferrum-Frontend 389b2af: its own words carry built-in Arabic and Hindi (478 words each, ui/src/locales, translated by the model and to be reviewed by native speakers), fetched for the page's language only. The labels it keeps in objects, its dialogs, its page titles and the words it keeps in variables go through t() as well, and the names and sizes it shows as they are keep their order right to left. Its pages are drawn once their words are in, and its entry carries only the parts of the kit it uses.

## 0.3.11

Rebuilt with Ferrum-Frontend 1f5981d: an action's link, code or token shown once is kept in a dialog to copy, and on a page that reads right to left, English left untranslated keeps its own order. Its own words go through the kit's t() (383 places), so a workspace's own words for its language reach them, and Admin, Interface words lists them under it (dist/words.json).

## 0.3.10

Rebuilt with Ferrum-Frontend 8a1c2e7: a workspace's own words for its interface (Admin, Interface words) reach its pages as they load; an attachment field that holds a picture shows it; and a value another record already has is said so, where the form said the record had been changed by someone else. Its own screens' margins, paddings, borders, alignment and insets go by the line's start and end, so they mirror right to left as the kit's do; what it places by coordinates (boards, timelines, charts, handles) stays as it was.

## 0.3.9

Rebuilt with Ferrum-Frontend 9d80f4f: right to left, its pages mirror as they read (icons that point along the line, margins and alignment by the line's start and end, arrow keys along it), and the records pages' words are in Arabic and Hindi.

## 0.3.8

Rebuilt with Ferrum-Frontend 204b713: a new record's box whose default is 1 shows ticked, as it is saved.

## 0.3.7

Rebuilt with Ferrum-Frontend 6cfda39: an action's dialog says every refusal, the errors on what the action made (another record's rows) among them, and an action with parameters and a confirmation asks once.

## 0.3.6

Rebuilt with Ferrum-Frontend b39fffb: its pages show times on a person's own clock when they chose one on their Account page, while today and due dates stay on the workspace's day.

## 0.3.5

Sending times, results and the review are on the workspace's clock, and a scheduled send is entered on it, its zone named beside the box. Rebuilt with Ferrum-Frontend d350579, so its records' pages show times on the workspace's clock too, a draft numbered on submit is headed as a draft, and a record of an app that is not installed says so.

## 0.3.4

Rebuilt with Ferrum-Frontend 20d08e5: a record page reads an empty number or check as the server does, so an action whose condition needs one shows, and a workspace's settings open as their one record.

## 0.3.3

- Before a campaign goes out, the review's Public URL and postal address findings open the settings page that fixes them (Mail's Communication Settings, Campaign Settings): they named the page and left people to find it.
- A subscription form has **HTML for Your Website**: a form to paste into a page, posting the address, the first name and the allowed attributes to the form's full address, with the hidden field that catches bots. Its page gave only the endpoint's path.
- The campaign report is **Email Campaign Performance** (`email_campaign_performance`): it shared its name with CRM's Campaign Performance, so with CRM installed `/api/reports/campaign_performance` ran CRM's, and a sent campaign's Results tab said "No results yet".

Both found walking marketing to consent in a browser. Built with Ferrum-Frontend 22d49b9.

## 0.3.2

Requires Comms 0.10, the release it is built and tested with: it asked for Comms 0.7, so with the platform's Comms 0.10 it could not be installed (found walking marketing to consent in a browser). Rebuilt with Ferrum-Frontend 22d49b9.

## 0.3.1

Rebuilt with Ferrum-Frontend ae13c69: in a workflow state that names what may change, the other fields show read-only, and the fields the state needs show required.

## 0.3.0: campaigns that belong to CRM's

With CRM installed, the **Campaigns and CRM** package (`campaigns_crm`) gives an email campaign the
CRM campaign it is part of, and CRM's Campaign Attribution counts the clicks on it from the address of
a won deal's lead or contact, before the deal was won, toward that campaign. Marketing users may read
CRM's campaigns to choose one.

## 0.2.2

Rebuilt with Ferrum-Frontend daeadda: after an action runs, a record page shows what the action said it did rather than only that it is done.

## 0.2.1

Rebuilt with Ferrum-Frontend 89b7cc7: a field's label names its control for assistive technology, and a record whose title is a link shows that record's title, not its id.

## 0.2.0

- Campaigns has an interface of its own at /campaigns/. Each campaign is one page, with its tab in the address:
  Setup (name, sender, subject, the line an inbox shows, who it goes to, A/B tests), Content, Review and
  Results. A draft saves by itself a moment after the last change, against the version on screen; if someone
  else changed the same thing, nothing is overwritten without asking.
- Write the email in HTML with what is needed to hand (details that change with each person, a few blocks that
  mail programs understand, a Mail template to start from) and see it as the server builds it, as it looks on
  a computer or a phone, as a sample person or a real contact, and for each version of an A/B test. Send a test
  to up to ten addresses from the same page.
- Before anything goes out, Review says how many people will get it and why the others are left out: those who
  unsubscribed, bounced, complained, are on the suppression list, have not confirmed, or are left out by your
  rules, counted the way sending counts. It also says what would stop the send (no Public URL, a sender that
  cannot send, an email that does not build) and what deserves a look (no postal address, a long subject,
  pictures without alternative text, an email Gmail would cut off). The count is taken again at the last
  moment, and you confirm the number you will actually reach.
- Results show the headline numbers with what each is a share of, and charts over time, hour by hour or day by
  day: emails sent, opens and clicks, unsubscribes and bounces. An A/B test shows each version's rate as the send
  went on, and when the winner was chosen. Links show their share of the emails that arrived. A sending
  campaign refreshes every minute. Each chart can be read as a table.
- Audiences: contacts by standing (subscribed, waiting to confirm, unsubscribed, bounced, blocked), how many
  joined and left in 30 days, and a segment builder whose count and sample of people follow every change
  without saving (with who would not be emailed, and why) and which says where a segment is used. Contacts can
  be imported from a CSV file: choose the columns, say what the people agreed to (the basis is kept on each
  contact), check who is new and who is blocked, then import in batches that can be stopped. An opt-out list
  unsubscribes the people on it, including those you already have.
- Campaigns and segments open on these pages from anywhere, and a campaign can be duplicated. The rest of the
  records stay in the records screens.
- New for other screens and agents: the campaign actions `audience_check` (who would get it, and what is
  missing) and `timeline` (events by hour or day), and the segment action `count` (counts rules without saving
  them). `preview` no longer locks the campaign or leaves an entry in its history, and is not a button on the
  records form any more (the campaign page shows it); Send Test Email there asks for the addresses.
- Needs Ferrum 0.3.2.

## 0.1.1

- Installs beside today's Mail app: it required Comms 0.1, so a workspace with Mail, Chat and
  Calendar as they are now (Comms 0.7) could not install it. It now requires Comms 0.7, the
  version its tests run against.
- Declares where it keeps people's personal data, so Administration → Personal data exports and
  erases it for a person (by email).

## 0.1.0

- First release: email marketing on top of the Mail app. Marketing contacts with consent evidence
  (time, source, keyed IP hash) and custom attributes, imported and deduplicated from Mail email
  groups, customers and CRM contacts and leads; segments on fields, attributes, group membership
  and engagement compiled to parameterized SQL; a workspace suppression list; email campaigns with
  preheaders, sandboxed templates, plain-text parts, audiences with exclusions, schedules and hourly
  limits, sent as Mail `Communication`s with every recipient claimed first (never mailed twice under
  concurrent workers); deterministic A/B tests decided by opens or clicks; signed open, click (no
  open redirect) and unsubscribe links with automatic opens counted apart; a signed bounce and
  complaint webhook; double opt-in signup forms; journeys with group, segment, attribute and
  anniversary triggers, waits in local time across daylight saving, branches, attribute and group
  steps, goals and exits; five reports and the Marketing Manager and Marketing User roles.
