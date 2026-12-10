# Brevity Tenant UI Mocks: Story

Timestamp: Thu 10 Dec 2026, 13:15 UTC.
User: Priya Nair (`priya@acme.dev`, `owner` in tenant `acme`, `member` in `northwind`).
Active app: `crm` (schema v3). Second app in `acme`: `ops` (schema v2).
Spec: [design/002_ui.md](../002_ui.md).

## Filesystem (`acme/crm`)

| Path | Kind | Size | Modified | Last actor |
| --- | --- | --- | --- | --- |
| `imports/q4_leads.csv` | text/csv | 2.4 KB | 12 min ago | `agent:etl-worker` |
| `imports/schema_notes.md` | text/markdown | 1.1 KB | 1 hr ago | `user:priya@acme.dev` |
| `imports/batch_dump.parquet` | application/octet-stream | 18.4 MB | 3 hr ago | `agent:etl-worker` |
| `reports/monthly/nov_pipeline.md` | text/markdown | 1.8 KB | 6 min ago | `agent:sales-bot` |
| `reports/monthly/revenue_chart.svg` | image/svg+xml | 4.2 KB | 6 min ago | `agent:sales-bot` |
| `reports/monthly/demo_walkthrough.mp4` | video/mp4 | 14.2 MB | yesterday | `user:priya@acme.dev` |
| `scripts/sync_deals.py` | text/x-python | 1.4 KB | 2 min ago | `agent:sales-bot` |
| `scripts/crm.brevity` | application/toml | 1.2 KB | 3 days ago | `user:priya@acme.dev` |

- Conflict state (`files.html?state=editor-conflict`): Priya opened `scripts/sync_deals.py` at ETag `4182-1320-1796908200`, edited batch size to `250`, and `agent:sales-bot` wrote a newer version (`4182-1410-1796908500`) adding retry jitter. Saving returns `412 Precondition Failed` and opens the diff resolver.

## Blob Storage (`acme/crm`)

Buckets: `attachments` (private), `exports` (`public_read: true`).

| Bucket | Key | Content-Type | Size |
| --- | --- | --- | --- |
| `attachments` | `contracts/2026/acme-msa.pdf` | `application/pdf` | 420 KB |
| `attachments` | `contracts/2026/helios-sow.pdf` | `application/pdf` | 312 KB |
| `attachments` | `avatars/elena.svg` | `image/svg+xml` | 2.1 KB |
| `attachments` | `avatars/marcus.svg` | `image/svg+xml` | 2.0 KB |
| `attachments` | `recordings/qbr_call.mp4` | `video/mp4` | 38.6 MB |
| `attachments` | `dumps/pg_snapshot.tar.gz` | `application/gzip` | 94.1 MB |
| `exports` | `2026-12/pipeline_summary.json` | `application/json` | 1.6 KB |
| `exports` | `2026-12/deals_export.csv` | `text/csv` | 18.2 KB |

- Blobs are strictly read-only in the UI. Text and JSON objects open in a read-only viewer with an immutable notice and no Save button.

## Database (`acme/crm`)

Tables:
- `contacts` (6 rows): `id` (UUID PK), `email` (TEXT UNIQUE), `full_name` (TEXT), `company` (TEXT), `notes` (TEXT), `embedding` (`vector(1536)`), `avatar_ref` (TEXT `blob://...`), `created_at` (TIMESTAMPTZ).
- `deals` (8 rows): `id` (UUID PK), `contact_id` (UUID FK → `contacts.id` ON DELETE CASCADE), `title` (TEXT), `amount_usd` (INT), `stage` (TEXT CHECK `lead|qualified|proposal|negotiation|won|lost`), `close_date` (DATE), `proposal_doc` (TEXT `fs://...`), `meta` (JSONB), `created_at` (TIMESTAMPTZ).

Total deal pipeline across 8 rows: `$424,500` (avg `$53,063`).
Saved views on `deals`: `All deals` (Grid, shared), `High-value pipeline` (Grid grouped/filtered, shared), `Deal board` (Kanban by `stage`, shared), `Compact list` (List, shared), `Account cards` (Gallery, personal), `Close calendar` (Calendar on `close_date`, shared), `New deal intake` (Form, shared).
Saved SQL queries: `Pipeline by stage`, `Top contacts by deal value`, `Cross-app ops + crm activity`.
