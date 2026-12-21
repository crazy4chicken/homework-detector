# Core Specification — Detection Engine, Cohort Analysis, and Evidence

Local specification for the `core/` Rust subproject. This document extracts the requirements owned by `core/` from the canonical design in [architecture.spec.md](../architecture.spec.md) and is tracked by the paired [core.task.md](core.task.md) and root [architecture.task.md](../architecture.task.md). If anything here conflicts with the canonical specification, the canonical specification wins.

## Scope and responsibilities

`core/` is the main detection engine. It owns:

- Run input validation, defect isolation, and the exclusion ledger; immutable raw-content snapshot semantics and content deduplication without collapsing distinct submissions.
- Deterministic unordered pair identity and symmetry; exhaustive and candidate pair evaluation; coverage ledger and candidate recall disclosure.
- Normalization views, deterministic chunking with raw-span provenance, chunk matching/canonicalization/aggregation, and version-keyed caching.
- Cohort-relative baselines (robust, contamination-aware, small-cohort-safe), navigational group summaries, and common-source/permitted-collaboration diagnosis.
- Separation of raw similarity, cohort-relative anomaly, alternative explanations, and calibrated/uncalibrated risk; threshold-policy versioning and review-priority bands.
- Run artifacts, pair records, evidence spans with raw-byte offset validation, deterministic ordering, version manifests, and cache/change provenance.

Owned requirements: `REQ-006`–`REQ-016`, `REQ-019`–`REQ-026`, `REQ-032`, `REQ-034`–`REQ-039`, and `REQ-052`.

External owners (out of scope here):

- Model definition, training, inference, evaluation, and calibration fitting: [model/model.spec.md](../model/model.spec.md) (`REQ-017`, `REQ-018`, `REQ-029`, `REQ-033`, `REQ-041`–`REQ-045`, `REQ-054`).
- Label ontology, hard-negative confounds, split hygiene, and dataset preparation: [datasets/datasets.spec.md](../datasets/datasets.spec.md) (`REQ-027`, `REQ-028`, `REQ-030`, `REQ-031`).
- HTTP contract, live server operations, and reviewer workflow/feedback: [server/server.spec.md](../server/server.spec.md) (`REQ-040`, `REQ-058`).
- WebUI: [web/web.spec.md](../web/web.spec.md) (`REQ-056`, `REQ-059`).
- Documentation site: [docs/docs.spec.md](../docs/docs.spec.md) (`REQ-057`).
- Global goal, proof boundary, privacy/security, determinism, versioning, and crate placement: [architecture.spec.md](../architecture.spec.md) (`REQ-001`–`REQ-005`, `REQ-046`–`REQ-051`, `REQ-053`, `REQ-055`, `REQ-060`).

## Public API contract

`core/` is the Rust library crate for orchestration, cohort analysis, and evidence (canonical placement and crate rules in `REQ-055` and `REQ-060`). Its public typed declarations are the boundary consumed by other subprojects; the shared encoder/scorer boundary is declared by `REQ-060` and implemented by `model/`. Callers consume these typed declarations rather than untyped maps or duplicate conventions.

Required typed surface, grounded in the owned requirements:

- **Input (`input`)** — `RunInput { manifest, submissions, trusted_context }`, `RunManifest` (schema/policy versions, run/cohort/assignment IDs, `ComparisonScope`, `ComparisonMode`, `CandidatePolicy { signals, budget_pair_ceiling, blocking_policy_version, approximate_index }` matching the server specification, shared sources, collaboration groups, `VersionManifest`), `Submission` (opaque `submission_id`, optional pseudonymous `author_key`, optional `language`, raw files), `RawFile` (base64 raw content, `file_id`, media type, raw content SHA-256), `SharedSource` (registry ID, provenance, scope), `CollaborationGroup`, `Exclusion`/`ExclusionReason`, `DetectionScope`, and `TrustedRunContext` (server-resolved submission cohort membership and cross-cohort approval; request flags are never authorization proof). `ComparisonScope` carries the declared `cohort_ids` and `cross_cohort_authorized` flag only; trusted membership and approval arrive separately. These carry the REQ-006, REQ-008, REQ-010, REQ-011, and REQ-014 scope/identity/candidate inputs.
- **Pairs and coverage (`coverage`)** — `PairStatus` with wire labels `evaluated`, `partial`, `not_evaluated` (REQ-037); `CoverageReason` with the closed REQ-015 reason set (`blocking`, `budget`, `invalid_content`, `excluded_scope`, `unsupported_media`, `other`); `CoverageLedger` with eligible/candidate/evaluated/partial/not-evaluated counts where `evaluated_pairs` includes `partial_pairs` and `eligible_pairs == evaluated_pairs + not_evaluated_pairs`, per-reason counts, completeness, inclusion/enumeration rules, enclosed `CandidateRecall` (`Validated { estimate, lower, upper, confidence_level, reference }` or `Unknown { method_version, blind_spots }`, REQ-016), and optional `Approximation` (index version and named parameters, REQ-016).
- **Model boundary (`model`)** — `Chunk { chunk_id, text, media_type }`, `Embedding { chunk_id, vector: Vec<f32> }`, `EncodingResult { artifact_id, artifact_sha256, embeddings }`, and `ModelBoundary` with ordered `encode(&[Chunk]) -> Result<EncodingResult, ModelError>` and raw-float-only `score(&BTreeMap<String, f64>) -> Result<f64, ModelError>`. Scored features are a unique, order-independent ordered map of names to finite values; duplicate names cannot be represented. This is the REQ-060 boundary: order and chunk IDs are preserved, provenance is carried, and `score` never returns a calibrated probability (REQ-032). The implementation lives under `model/`.
- **Normalization, chunking, matching** — Raw-span evidence carries `ViewRef { view_id, view_version }` and `chunk_id` (REQ-019, REQ-020). Chunk provenance (parent file, raw byte span, normalized-view span, size), versioned tiny/boilerplate filtering with excluded spans, canonical unique raw-span pair aggregation, and cache-key provenance are core responsibilities (REQ-019–REQ-021, REQ-052).
- **Evidence (`evidence`)** — `RawSpan` with `side`, `file_id`, `content_sha256`, zero-based half-open `start_byte`/`end_byte`, declared `encoding`, 1-based `LineColumn` (`Available` or `Unavailable { reason }`), `view`, `chunk_id`, `excerpt_sha256`, and `excerpt_byte_length`; `EvidenceSpanPair { evidence_id, left, right, annotations }`; `EvidenceAnnotation` for boilerplate/shared-source/permitted-collaboration/repeated spans; `EvidenceValidation` for emission-time checks. These implement REQ-038 and REQ-039.
- **Risk, cohort context, explanations (`risk`)** — `RawSimilarity` (localized match strength, two-sided matched coverage, spatial distribution, matched chunk pairs, exact-match flag; never calibrated risk), `CohortBaseline`/`CohortRelative` (baseline kind, version, independent peer-pair count, robust estimator, contamination/fallback, small-cohort caveat, leave-cluster-out; focal pair excluded by contract), `AlternativeExplanation`/`ExplanationStatus` with registry/collaboration provenance only when evidenced, `SupportScope`, `ApplicabilityDomain`, `Uncertainty`, `CalibratedRisk` (target, reference population, base rate, value, uncertainty, applicability, support), `UncalibratedRisk` (ordinal score, caveat, small-cohort caveat), `RiskEstimate` (calibrated or uncalibrated only), `RiskBand`, and `RiskAssessment` (estimate, band, calibration version, threshold policy version, small-cohort caveat). These implement REQ-022–REQ-026, REQ-032, REQ-034, and REQ-035.
- **Run artifact and orchestration (`detection`)** — `PairRecord` with canonical `pair_id`, scope, mode, left/right submission IDs, `status`, optional `rank`, deterministic `tie_breaker`, raw similarity, cohort-relative measure, risk, explanations and explanation status, evidence spans, reason codes, and version references; `GroupSummary` retaining only evaluated pair IDs with threshold-policy version and common-source warning/summary; deterministic `AuditRecord` sequence; `RunArtifact` containing manifest, coverage ledger, pairs, groups, exclusions, and audit trail; `DetectionEngine::detect(RunInput) -> Result<RunArtifact, DetectionError>` with content-redacted diagnostics (REQ-036, REQ-037, REQ-039, REQ-052).
- **Shared review records** — Core records expose the explanation, evidence, risk-band, and status fields the server review workflow consumes (`REQ-040` is owned by [server/server.spec.md](../server/server.spec.md)); the label ontology wire values are owned by [datasets/datasets.spec.md](../datasets/datasets.spec.md) and `REQ-027`.

No third-party dependencies beyond the Rust standard library are required or mandated by this specification (`REQ-060`).

## Requirements

The requirement text and acceptance criteria below are extracted intact from `architecture.spec.md`.

### Inputs, validation, and scope

**REQ-006 — Run manifest and authorization.** Every run MUST declare schema and policy versions, run/cohort/assignment identifiers, comparison scope, mode, and submissions containing opaque submission IDs, optional pseudonymous author keys, and raw files with media type (text, code, or mixed). Cross-cohort comparison MUST be explicitly authorized and recorded. Optional declared context may include permitted-collaboration membership, language, and known shared-source references.
*Acceptance:* a run with a missing scope, duplicate submission IDs, or unauthorized cross-cohort references is refused before scoring.

**REQ-007 — Validation and isolation.** Validation MUST check manifest structure, ID uniqueness, file readability, media-type eligibility, decodability for text/code, configured size limits, and safe file paths. Invalid submissions or files MUST be isolated with a reason code; they MUST NOT receive a low-risk score or disappear silently. Per-file defects must not abort an otherwise valid cohort.
*Acceptance:* a cohort containing one unreadable or oversized file completes; the exclusion ledger identifies the file and reason; affected pairs are marked partial or not evaluated rather than scored as low risk.

**REQ-008 — Immutable raw content and no silent truncation.** Raw files and their content hashes MUST be stored immutably for the run. Decoding, normalization, or analysis limits MUST NOT replace or silently truncate raw content. A size or resource limit MUST skip or explicitly flag a file/submission with its scope recorded.
*Acceptance:* every evidence offset resolves against the original file bytes and hash; a file above a limit is reported as skipped, never scored on a prefix.

**REQ-009 — Identity versus content deduplication.** Exact duplicate content MAY share encoding, cache entries, and chunk vectors, but distinct submissions MUST remain distinct in pair records. A pair consisting of exact duplicates MUST still be emitted as one evaluated pair with exact-match evidence.
*Acceptance:* two submissions with identical bytes produce one pair record containing exact-match spans; deduplication never reduces the pair count or hides a match.

**REQ-010 — Known shared-source registry.** The run MAY include an authorized registry of known shared sources—assignment starter files, templates, licensed snippets, common libraries, approved prior examples—with provenance and scope. Matches against registry content MUST be cited by registry identifier as an alternative explanation. Without a matching registry entry, the system MUST NOT assert a specific external source.
*Acceptance:* a match to a registry starter file yields a `shared_source` explanation citing that entry; with no registry entry, the output may describe repeated content but not name a source.

### Unordered pairs and comparison modes

**REQ-011 — Unordered pair identity and symmetry.** A pair MUST contain two distinct submissions from the authorized scope. Its identifier MUST be derived deterministically from the scope and the unordered pair of submission IDs, so that input order has no effect. There MUST be no self-pairs and no duplicate directed records.
*Acceptance:* for submissions `A` and `B`, exactly one pair exists; swapping their manifest order preserves pair identity, score, rank, and evidence with left/right labels exchanged.

**REQ-012 — Pair-level aggregation.** A submission pair MUST consider all eligible files and chunks on both sides. Matched chunks MUST be canonicalized into unique, non-overlapping or explicitly linked raw-span pairs. Pair scores MUST reflect localized match strength plus matched coverage on both sides and must not rely only on whole-document mean similarity; repeated identical boilerplate MUST NOT count as multiple independent matches.
*Acceptance:* in long submissions that share one copied paragraph, evidence surfaces that paragraph even when whole-document similarity is low; duplicate chunk matches are collapsed deterministically.

#### Exhaustive mode

**REQ-013 — Exhaustive mode.** Exhaustive mode MUST evaluate every eligible unordered pair in the declared scope: `evaluated + skipped` MUST equal the eligible pair count, with a reason for every skipped pair. Within each evaluated pair, chunk comparison MUST be complete unless the run explicitly declares an approximate index; an approximation inside a pair makes the run approximate (or candidate), not exhaustive.
*Acceptance:* the coverage ledger reconciles exactly; a run using approximate within-pair search is visibly labeled approximate and cannot claim exhaustive coverage.

#### Candidate mode

**REQ-014 — Candidate generation.** Candidate mode MAY evaluate a subset of pairs. Candidate generation MUST operate at local/chunk granularity using at least two complementary signals—for example, exact or fuzzy lexical fingerprints plus shared-encoder chunk retrieval—so that a single copied passage can nominate a pair whose whole-document vectors are dissimilar. Exact-content matches MUST always be candidates. The candidate set MUST be the union of signals, deterministic under a recorded budget/blocking policy, and MUST NOT use identity, timestamps, filenames, or submission order.
*Acceptance:* a partially copied paragraph in long documents becomes a candidate despite low whole-document similarity; permuting submissions yields the same candidate pair set.

**REQ-015 — Coverage ledger and missing coverage.** Every run MUST emit a coverage ledger counting eligible pairs, candidate pairs, evaluated pairs, and not-evaluated pairs by reason (blocking, budget, invalid content, excluded scope, unsupported media, other). Unevaluated pairs MUST be represented as `not_evaluated`, never as low risk. If enumerating every missing pair is impractical, the run MUST provide exact counts, inclusion rules, and an authorized way to enumerate them. Candidate-mode outputs MUST state that coverage is incomplete.
*Acceptance:* counts sum to the eligible total; a reviewer can determine whether a given pair was evaluated or why it was not; no aggregate "no matches found" claim covers unevaluated pairs.

**REQ-016 — Candidate recall and approximations.** Candidate generator recall versus exhaustive reference MUST be measured on evaluation cohorts and reported with uncertainty and known blind spots. For an operational candidate run, the output MUST state either a validated recall estimate or `unknown`; approximate indices MUST record their version and parameters. Mode and scope MUST be visible on every pair result and summary.
*Acceptance:* a candidate run carries a recall field and an incomplete-coverage warning; candidate and exhaustive results are never merged into an unlabeled claim.

### Normalization and chunking

**REQ-019 — Normalization views.** Raw content MUST remain immutable. One or more deterministic, versioned matching views MAY be derived (for example, line-ending/whitespace normalization, formatting-insensitive code, optionally case- or comment-insensitive analysis). Every view MUST retain a mapping to raw spans; destructive transformations are optional views only and MUST NOT delete or alter raw evidence. The view used for each match MUST be recorded.
*Acceptance:* changing normalization creates a new version; every normalized span maps to a valid raw range; a match found in a stripped-comment view still cites raw evidence and notes the view.

**REQ-020 — Deterministic chunking.** Chunking MUST be deterministic and identical across submissions. Boundaries SHOULD follow structural units where available (paragraphs, sentences, code files/functions/blocks) with bounded-size overlapping fallback. Every chunk MUST reference its parent file, raw byte span, normalized-view span, and size; chunks without provenance are prohibited. Tiny/boilerplate filtering MUST be versioned and record excluded spans.
*Acceptance:* re-running yields identical chunks; every chunk validates against its file; a copied passage that crosses a boundary is recoverable through overlap or merged evidence.

**REQ-021 — Chunk matching, aggregation, and caching.** For each evaluated pair, chunk matches MUST be found across both sides (or via a validated index whose recall is declared as in REQ-016), canonicalized to unique raw-span pairs, and aggregated using match strength, coverage on both sides, and spatial distribution—not mean similarity alone. One strong localized match MUST remain visible. Encoder/chunk results MAY be cached only by a key that includes content hash and all preprocessing, chunking, and encoder versions.
*Acceptance:* identical content and versions reuse cache results; any version change invalidates the cache; a single copied paragraph appears as top evidence even in large files.

### Cohort context and copying groups

**REQ-022 — Cohort definition and cohort-aware baseline.** A cohort is the authorized set of submissions for a declared assignment and offering/scope; pooling across offerings is a declared reference population. Pair risk MUST include a cohort-relative component estimated from independent peer pairs in the same assignment, stratified by modality, language, and length where sample size supports it. The baseline MUST exclude the focal pair and its submissions. Raw similarity MUST remain visible alongside the relative measure.
*Acceptance:* when a common starter file raises similarity across the whole cohort, a focal pair is not automatically top-ranked merely because its raw similarity is high; cross-cohort runs record a different baseline and calibration scope.

**REQ-023 — Robust baselines and high-prevalence contamination.** Cohort statistics MUST use robust summaries (for example median/MAD or trimmed quantiles) and leave-cluster-out logic when known groups exist. If a large share of the cohort shares dominant spans or forms a dense high-similarity network, the system MUST detect that the empirical cohort baseline is contaminated, warn, and fall back to a template-aware or pooled prior baseline instead of reporting mass high risk.
*Acceptance:* a cohort where most pairs share starter code produces a common-source warning and does not label most of the cohort as high risk; the baseline fallback is recorded.

**REQ-024 — Small cohorts.** Below a configured, recorded minimum number of independent peer pairs, the system MUST NOT report empirical cohort percentiles. It MUST use a versioned pooled prior baseline with widened uncertainty, or report only an ordinal/uncalibrated rank, and MUST display a small-cohort caveat.
*Acceptance:* a very small cohort shows no unsupported percentile; output identifies the prior/fallback or uncalibrated status.

**REQ-025 — Copying-group presentation.** Groups of above-threshold pairs MAY be clustered for reviewer navigation, but they are not verdicts. Every group MUST retain per-edge evidence; unobserved pairs MUST NOT be inferred transitively (`A–B` and `B–C` do not establish `A–C`). Small components are reviewed edge by edge. Large or dense components MUST trigger the common-source diagnosis in REQ-026 and include an explanation summary; they MUST NOT be labeled a copying ring. Group thresholds and versions MUST be recorded.
*Acceptance:* a group view lists only evaluated edges with evidence; no synthetic transitive edges are created; a large dense component produces a common-source explanation summary.

**REQ-026 — Common-source diagnosis.** Evidence spans MUST be checked against the known shared-source registry, assignment starter/template material, common library/boilerplate patterns, and spans repeated across many otherwise unrelated submissions. The output MUST present alternative explanations and their confidence. If shared-source or permitted-collaboration material fully explains the evidence, the pair MUST be classified as explained, not copying-positive. Named source attribution requires registry or equivalent evidence.
*Acceptance:* a pair whose shared content is the provided starter file is marked `shared_source` with the matching spans; no specific external source is named without evidence.

### Calibration output and threshold policy

**REQ-032 — Similarity is not a probability.** Raw similarity MUST be reported separately from risk. Calibrated risk MUST state its target (for example, likelihood of `copying_positive` under a named label definition), reference population, and base-rate assumption. Outputs MUST NOT label a value as "probability of cheating." Without calibration support, only an ordinal score may be reported.
*Acceptance:* no output field or label presents a raw score as misconduct probability; calibrated values identify target and base-rate context.

**REQ-034 — Uncertainty and out-of-distribution behavior.** Every calibrated risk MUST carry an uncertainty interval or band and an in-domain/out-of-domain status. If inputs are outside calibration support or sample size is insufficient, the system MUST output `uncalibrated` with an ordinal score and a caveat, not a numeric probability. Small cohorts using a pooled prior MUST carry the small-cohort caveat.
*Acceptance:* an unrecognized language or modality with no calibration support returns `uncalibrated`; no numeric probability is emitted.

**REQ-035 — Threshold policy.** Review thresholds MUST be selected from validation/calibration performance against explicit reviewer capacity and cost, MUST be versioned, and MUST NOT be universal or interpreted as sanction severity. Risk bands express review priority. Threshold changes MUST NOT alter raw similarity or evidence.
*Acceptance:* a threshold update changes only bands/ranking policy under a new version and is recorded; historical outputs retain their original threshold version.

### Outputs, evidence, and review records

**REQ-036 — Run artifact.** Every run MUST produce a manifest, coverage ledger, version identifiers, pair records, group summaries, and an audit log, in deterministic order. The artifact MUST state mode, scope, evaluated and unevaluated pair counts, exclusions, thresholds, and calibration version.
*Acceptance:* an authorized consumer can reconstruct what was compared, what was skipped and why, and which policy produced each band.

**REQ-037 — Pair record.** Each evaluated pair record MUST include: canonical pair identifier, submission IDs, scope and mode, status (`evaluated`, `partial`, `not_evaluated`), raw similarity measures, cohort-relative measures, calibrated risk with uncertainty/support, alternative-explanation flags, evidence spans, reason codes, and all relevant versions. Ranking MUST have a deterministic tie-breaker.
*Acceptance:* records validate against the output schema; an unevaluated pair cannot carry a low-risk score; rerunning yields the same order for tied scores.

**REQ-038 — Evidence offsets.** Each evidence span MUST identify the side, file identifier and content hash, zero-based half-open raw byte offsets `[start_byte, end_byte)` into the immutable stored file bytes, 1-based line/column derived from the declared encoding (or marked unavailable), matching view and chunk identifiers, and a hash/length of the exact excerpt. Offsets into normalized text alone are insufficient. Every span MUST be validated against raw bytes at emission.
*Acceptance:* all emitted spans satisfy `0 <= start_byte < end_byte <= byte_length`, resolve to the file hash, and excerpt-hash match; any failing span blocks that evidence entry and is logged.

**REQ-039 — Evidence truthfulness and sufficiency.** Evidence MUST consist of actual matched span pairs from evaluated content; generated or reconstructed text MUST NOT be presented as evidence. Returned evidence MUST be the strongest non-overlapping aligned spans with minimal necessary context; a fuller match list MAY be available to authorized reviewers. Boilerplate/common-source spans MUST be annotated. A no-match result emits no fabricated evidence.
*Acceptance:* every evidence excerpt verifies to raw content; the top evidence includes a localized copied passage in partial-copy tests; no evidence exists for `not_evaluated` pairs.

### Reproducibility and change control

**REQ-052 — Cache provenance and change control.** Cache keys MUST include content hashes and all preprocessing/chunking/encoder versions; any change invalidates affected artifacts. Outputs MUST preserve provenance from raw bytes through chunk, encoding, match, score, and evidence. Historical runs remain immutable and traceable; threshold or calibration updates create new versions. `REQ` identifiers remain stable and are extended, never silently redefined.
*Acceptance:* cache hits occur only for exact key matches; old runs retain their original versions; a behavioral change is traceable to a new or added requirement/version.
