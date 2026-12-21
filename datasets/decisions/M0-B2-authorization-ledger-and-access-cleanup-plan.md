# M0.2 Authorization Ledger and Access / Retention / Withdrawal / Cleanup Plan

**Status: STALE DRAFT PLAN — NEEDS REVISION AGAINST REMOTE SPEC 5c454f6; EMPTY REAL-DATA REGISTER; NO REAL-DATA AUTHORIZATION RECORDED; OD-04 SYNTHETIC APPROVAL RECORDED.** This draft predates remote commit 5c454f6 and does not yet include the new approved-retention-expiry intake rule (deny when missing/expired), required demo purge at demo end or earlier deadline, offline resolver path/UTF-8/revocation hardening, or the new package schema/digest custody requirements. [datasets.spec.md](../datasets.spec.md) wins until this plan is revised. This document is not an authorization and grants no access to real content. Real-data use requires the user/maintainer-approved M0.1 protocol, user-provided authorization records, and approved retention expiry. The only recorded approval is OD-04 for pure synthetic development-only fixtures.

Prepared by: Role B (`datasets/`), 2026-12-21.

## 1. Authorization ledger

### 1.1 Entry requirements

Every pilot or evaluation source needs an entry supplied or confirmed by the authorization owner, not invented by B. Each entry must satisfy the `IngestionAuthorization` scope in [datasets.spec.md](../datasets.spec.md):

| Field | Meaning / rule |
| --- | --- |
| `authorization_id` | Non-empty owner-issued identifier of the recorded authorization |
| `policy_version` | Version of the authorization policy under which the record was issued |
| `assignment_id` | Assignment covered by the authorization |
| `cohort_ids` | Non-empty covered cohort list; every example cohort must be in it |
| `cross_cohort_authorized` | True only on an explicit owner authorization; otherwise cross-cohort ingestion is refused |
| `authorized_by` | Named authorizer from the owner's record |
| `authorized_on` | Authorizer-recorded date |
| Source and data owner | Where the content comes from and who is accountable for it |
| Allowed purpose | Pilot / development fixture / locked evaluation / demo extracts, as explicitly authorized |
| Storage and retention | Approved custody location and retention period; required before any real content is acquired |
| Withdrawal contact and terms | How a submission is withdrawn and what must then be removed or invalidated |
| Record location and SHA-256 | Where the signed/recorded authorization is kept and the hash of that immutable record |

The register holds opaque governance metadata only. It must not hold raw student content, identity mappings, or secrets. Any identity mapping is kept separate and access-restricted under REQ-046.

### 1.2 Register — current contents

| Field | Value |
| --- | --- |
| Recorded real-data authorizations | **None.** No authorization record has been provided. |
| Approved synthetic development fixture | **Approved by Lead/user on 2026-12-21 (OD-04).** Pure synthetic development-only fixture `m1-synthetic-development` version `1.0.0` at [m1-synthetic-v1](../fixtures/m1-synthetic-v1/README.md): 19 examples, all `synthetic = true` and `split = train`; contains no real content. **Follow-up same date (option 1):** approved expanded supplementary synthetic fixture `m1-synthetic-development-v2` version `1.0.0` at [m1-synthetic-v2](../fixtures/m1-synthetic-v2/README.md): 22 additional examples, all `synthetic = true` and `split = train`, no real content. |
| Authorized sources available to B | **No real data sources.** The only available fixture is the OD-04-approved pure synthetic development fixture above. |
| Last updated | 2026-12-21 (OD-04 approval and delivered synthetic fixture recorded) |

No row is added until the owner supplies a complete record. An incomplete record stays out of force and is listed only as an open request; it never authorizes acquisition. If the owner later names a real authorization, the ledger records it here with its immutable record location/hash, and every dependent source must trace to it. The OD-04 synthetic approval is recorded above and in the fixture manifest; it is **not** an `IngestionAuthorization` row and does not authorize any real source.

### 1.3 Refusal behavior

Requests that lack an active authorization, name an uncovered cohort, request cross-cohort content without `cross_cohort_authorized`, or fall outside the allowed purpose or assignment are refused with typed reason codes and no raw content. Refusals are logged by pseudonymous identifiers and reason code only. B never upgrades a label, fabricates a cohort, or backfills an authorization after acquiring content.

## 2. Access plan

### 2.1 Role access matrix

| Artifact or action | A (`model/` development) | Lead (frozen pipeline) | B (`datasets/` custodian / evaluation) | Docs and demo |
| --- | --- | --- | --- | --- |
| Development/calibration exchange rows and companion metadata | Allowed: the versioned development/calibration handoff only | Allowed as frozen-pipeline inputs | Allowed | No raw rows |
| Locked `test` rows, labels, gold spans, resolver access | **Never** | **Never** | Read-only inside B-controlled evaluation workspace only | Only explicitly authorized, scope-protected demo evidence |
| Raw authorized content | Only via the authorized resolver inside its scope, for evaluator consumption | Only authorized input through the resolver | Custodian; working access only in approved local custody | Only minimum excerpts explicitly authorized for demo |
| Adjudications, gold spans, strata, split proof, companion metadata | Development/calibration scope only in the handoff | As needed for the frozen pipeline input package | Full custody | Only authorized demo scope |
| Frozen aggregate results and report | Aggregate outputs needed for review/sign-off | Review/sign-off | Full custody | Simplified Chinese public summary within authorization |
| Authorization ledger and custody/audit records | No | Governance confirmation only | Custodian | No |

No working copy of locked-test content enters the model-development workspace. Evaluation performs no external content egress; copying raw content into logs, fixtures, issues, chat, or version control is prohibited. Git-tracked records carry hashes, identifiers, counts, and refusals, never raw content.

### 2.2 Authorized content resolver checks and logging

Before returning bytes, the resolver verifies the active authorization context, the example/side/file reference, expected `content_sha256`, and any requested raw byte range against immutable raw bytes. It denies out-of-scope or unauthorized cross-cohort requests with typed reason codes. Access log entries are pseudonymous and contain no raw content, no excerpts, and no identity mapping. Planned fields:

| Log field | Example content type | Raw content allowed? |
| --- | --- | --- |
| Log/request identifier; operator role | Opaque identifiers | No |
| Authorization ID; policy version | Ledger identifiers | No |
| Example ID, side, file ID | Opaque identifiers only | No |
| Expected content SHA-256 | Hex digest | No |
| Requested byte range | Integers | No |
| Decision (`allowed` / `denied`) and typed reason code | Closed values | No |
| Access timestamp | UTC timestamp | No |

Only B, or a role explicitly authorized by the recorded policy, may read the access log. Logs live in the approved custody location, not in a public repository.

## 3. Working-data and derived-artifact inventory

The plan covers all places content can exist or be derived. Until real authorizations exist, every content-bearing location below must be empty.

| Category | Examples | Control |
| --- | --- | --- |
| Authorized raw content | Immutable copies of authorized submissions, their file-level hashes and manifest | Approved local custody only; never committed; access logged |
| Working copies | Extracted archives, normalized text views, chunk maps, temporary files | Minimum necessary; approved location; removed or invalidated at cleanup |
| Caches and indexes | Content-addressed data cache, temporary lookup caches, any retrieval index | Treated as sensitive as raw content; removed or invalidated |
| Content-bearing logs and outputs | Error dumps, debug traces, temporary extracts, resolver output files | Must not be produced by default; if produced, treated as working data and removed |
| Derived artifacts | Embeddings, feature records, similarity graphs, calibration extracts, reviewer notes, and any other item derived from withdrawn content | Inherit source access and retention; removed/invalidated on withdrawal where required by REQ-047 |
| Retained custody and report artifacts | Locked bundle metadata and hashes, split proof, evaluation report, audit records, authorization ledger | Retained only as the approved policy permits; report is an authorized artifact |

Storage requirements: the approved custody location is recorded with the authorization; local private paths under `datasets/raw/` or `datasets/private/` are git-ignored but are not by themselves an approved encrypted store. Where policy requires encryption at rest or access audit, the approval record names the mechanism before acquisition. No external service, telemetry, or unapproved network destination is used.

## 4. Retention, withdrawal, and cleanup procedure

### 4.1 Triggers

- retention period expiry for a source or object;
- withdrawal of a submission or revocation by the authorizer;
- purpose complete (evaluation and authorized demo finished);
- policy or scope change that removes the basis for retention;
- discovery of content outside an authorized scope.

### 4.2 Withdrawal procedure

1. Record the withdrawal request and identify affected authorization, example/submission references, bundle/run/report versions, and derived artifacts by hash or opaque ID.
2. Revoke access to the affected objects; stop any further evaluation use.
3. Delete or invalidate raw working copies, caches, temporary extracts, content-bearing logs, and derived artifacts as the authorized policy requires, including indexes and embeddings. Mark unrecoverable any item that cannot be deleted directly.
4. Retain only custody, report, and audit records that the policy permits, recording any resulting limitation on prior results.
5. Verify cleanup; record operator, date, objects, hashes, actions, and verification result in `CleanupRecord`; update the ledger and notify the governance owner.

### 4.3 Cleanup record

`CleanupRecord` contains `cleanup_id`, affected bundle/run/report version references, and separate lists of removed, invalidated, and retained objects with hashes, operator, date, and verification result. It covers working copies, caches, temporary extracts, content-bearing logs, and withdrawn-data derived artifacts. A cleanup is not marked complete until verification passes. No sensitive working residue may remain at final sign-off.

### 4.4 Retention defaults (proposed, pending approval)

Real content is not acquired until the authorization specifies retention and cleanup terms. The default is minimum necessary retention: no copy beyond an approved local custody location, no raw content in version control or logs, and disposal at the earliest approved trigger. A permitted aggregate report may outlive raw content only if the approved policy explicitly allows it.

## 5. Current status, gaps, and handoff

| Item | State |
| --- | --- |
| M0.1 protocol | Draft; only OD-04 synthetic-fixture approval recorded, all other decisions pending ([M0-B1 decision record](M0-B1-authorized-data-custody-and-evaluation-protocol.md)) |
| Real authorizations in ledger | None provided |
| Synthetic development fixture approval | Approved 2026-12-21 by Lead/user (OD-04); fixtures delivered at [m1-synthetic-v1](../fixtures/m1-synthetic-v1/README.md) and the option-1 follow-up [m1-synthetic-v2](../fixtures/m1-synthetic-v2/README.md) |
| Access policy version, retention policy version, storage location | To be supplied by owner |
| Cleanup verification method | To be approved with the retention plan |
| Content-bearing data under B custody | No real content. Only the pure synthetic development fixtures (v1 and supplementary v2) exist; both are development-only, train-only, and not effectiveness evidence. |

**Handoff.** Lead/user: supply or refuse the real-data authorization records, retention/access policy versions, approved storage, withdrawal contact, and cleanup verification method. A and Lead: confirm the no-locked-test-access boundary. This plan grants no real-data access until those inputs exist and the M0 gate is recorded; the separate OD-04 approval covers only the pure synthetic development-only fixture.
