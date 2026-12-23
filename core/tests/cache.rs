mod common;

use std::rc::Rc;

use common::{
    DEFAULT_FILE_ID, RUN_COHORT, input_with, manifest_for, memberships, seal, sha256_hex,
    submission, text_file,
};
use homework_core::cache::{
    CacheIdentity, EmbeddedVectors, EmbeddingCache, EmbeddingCacheKey, PreprocessedFile,
    PreprocessingCache,
};
use homework_core::model::ModelIdentity;
use homework_core::replay::{AnalysisContextProvenance, EffectiveAnalysisContext};
use homework_core::{PreparedRun, RunManifest, Submission};

fn standard_submissions() -> Vec<Submission> {
    vec![
        submission(
            "a",
            vec![text_file(
                DEFAULT_FILE_ID,
                b"alpha shared passage for cache input",
            )],
        ),
        submission(
            "b",
            vec![text_file(
                DEFAULT_FILE_ID,
                b"beta distinct passage for cache input",
            )],
        ),
    ]
}

fn prepare_with(
    submissions: Vec<Submission>,
    configure: impl FnOnce(&mut RunManifest),
) -> (PreparedRun, AnalysisContextProvenance) {
    let mut manifest = manifest_for(&[RUN_COHORT]);
    configure(&mut manifest);
    let entries: Vec<(&str, &str)> = submissions
        .iter()
        .map(|item| (item.submission_id.as_str(), RUN_COHORT))
        .collect();
    let cohorts = memberships(&entries);
    let run = seal(input_with(submissions, cohorts, manifest));
    let manifest = run.manifest.clone();
    let prepared = run.prepare().expect("cache fixture run should prepare");
    let context = EffectiveAnalysisContext::from_prepared(&prepared, &manifest)
        .expect("cache fixture analysis context should build");
    (prepared, context.provenance())
}

fn content_sha(prepared: &PreparedRun, submission_id: &str) -> String {
    prepared
        .submissions()
        .iter()
        .find(|item| item.submission_id() == submission_id)
        .and_then(|item| item.files().first())
        .map(|file| file.content_sha256().to_owned())
        .expect("fixture submission file exists")
}

fn actual_model_identity() -> ModelIdentity {
    ModelIdentity {
        encoder_id: "homework-model-hashed-ngram-shared-encoder@1.0.0".to_owned(),
        encoder_sha256: "02122716a4911ea0a8d3482be57588d2793c3983e12f914e9b4e7f4c1be4cbf2"
            .to_owned(),
        encoder_version: "1.0.0".to_owned(),
        model_revision: None,
        preprocessing: None,
        pooling: None,
        device: None,
        scorer: None,
        scorer_v1: false,
        runtime: "cpython-3.12.16-homework-model".to_owned(),
    }
}

#[test]
fn preprocessing_key_invalidates_on_scope_context_version_and_input() {
    let (base_prepared, base_context) = prepare_with(standard_submissions(), |_| {});
    let base_identity = CacheIdentity::new(base_prepared.scope(), &base_context);
    let base_content_sha = content_sha(&base_prepared, "a");
    let base_key = base_identity.preprocessing_key(base_content_sha.clone());
    let same_key = CacheIdentity::new(base_prepared.scope(), &base_context)
        .preprocessing_key(base_content_sha.clone());
    assert_eq!(same_key, base_key);

    let mut changed_scope = base_prepared.scope().clone();
    changed_scope.assignment_id = "assignment-other".to_owned();
    let changed_scope_identity = CacheIdentity::new(&changed_scope, &base_context);
    assert_ne!(
        changed_scope_identity.scope_sha256,
        base_identity.scope_sha256
    );
    assert_eq!(
        changed_scope_identity.analysis_context_sha256,
        base_identity.analysis_context_sha256
    );
    assert_ne!(
        changed_scope_identity.preprocessing_key(base_content_sha.clone()),
        base_key
    );

    let (scoped_prepared, scoped_context) = prepare_with(standard_submissions(), |manifest| {
        manifest.assignment_id = "assignment-other".to_owned();
    });
    let scoped_key = CacheIdentity::new(scoped_prepared.scope(), &scoped_context)
        .preprocessing_key(base_content_sha.clone());
    assert_ne!(scoped_key, base_key);

    let mut grouped_submissions = standard_submissions();
    for item in &mut grouped_submissions {
        item.author_key = Some("shared-author".to_owned());
    }
    let (context_prepared, context_provenance) = prepare_with(grouped_submissions, |_| {});
    assert_eq!(context_prepared.scope(), base_prepared.scope());
    assert_eq!(content_sha(&context_prepared, "a"), base_content_sha);
    let context_identity = CacheIdentity::new(context_prepared.scope(), &context_provenance);
    assert_eq!(context_identity.scope_sha256, base_identity.scope_sha256);
    assert_ne!(
        context_identity.analysis_context_sha256,
        base_identity.analysis_context_sha256
    );
    assert_ne!(
        context_identity.preprocessing_key(base_content_sha.clone()),
        base_key
    );

    let (version_prepared, version_context) = prepare_with(standard_submissions(), |manifest| {
        manifest.versions.normalization_versions = vec!["normalization-2".to_owned()];
        manifest.versions.chunking_version = "chunking-2".to_owned();
    });
    assert_eq!(version_prepared.scope(), base_prepared.scope());
    let version_key = CacheIdentity::new(version_prepared.scope(), &version_context)
        .preprocessing_key(base_content_sha.clone());
    assert_ne!(version_key, base_key);

    let mut changed_view = base_key.clone();
    changed_view.view_id = "other-view".to_owned();
    assert_ne!(changed_view, base_key);
    let mut changed_view_version = base_key.clone();
    changed_view_version.view_version = "v2".to_owned();
    assert_ne!(changed_view_version, base_key);
    let mut changed_chunking = base_key.clone();
    changed_chunking.chunking_version = "other-chunking".to_owned();
    assert_ne!(changed_chunking, base_key);
    let mut changed_filtering = base_key.clone();
    changed_filtering.filtering_version = "other-filtering".to_owned();
    assert_ne!(changed_filtering, base_key);

    let mut changed_submissions = standard_submissions();
    changed_submissions[0] = submission(
        "a",
        vec![text_file(
            DEFAULT_FILE_ID,
            b"alpha changed passage for cache input",
        )],
    );
    let (input_prepared, input_context) = prepare_with(changed_submissions, |_| {});
    assert_eq!(input_prepared.scope(), base_prepared.scope());
    let input_identity = CacheIdentity::new(input_prepared.scope(), &input_context);
    assert_eq!(input_identity.scope_sha256, base_identity.scope_sha256);
    assert_eq!(
        input_identity.analysis_context_sha256,
        base_identity.analysis_context_sha256
    );
    let changed_content_sha = content_sha(&input_prepared, "a");
    assert_ne!(changed_content_sha, base_content_sha);
    assert_ne!(
        input_identity.preprocessing_key(changed_content_sha),
        base_key
    );
}

#[test]
fn embedding_key_invalidates_on_preprocessing_model_and_tokenizer() {
    let (prepared, context) = prepare_with(standard_submissions(), |_| {});
    let preprocessing_key = CacheIdentity::new(prepared.scope(), &context)
        .preprocessing_key(content_sha(&prepared, "a"));
    let model = actual_model_identity();
    let base_key = EmbeddingCacheKey::new(&preprocessing_key, &model, "tokenizer-1");
    let same_key = EmbeddingCacheKey::new(&preprocessing_key, &model, "tokenizer-1");
    assert_eq!(same_key, base_key);

    let mut other_preprocessing = preprocessing_key.clone();
    other_preprocessing.content_sha256 = sha256_hex(b"other content");
    assert_ne!(
        EmbeddingCacheKey::new(&other_preprocessing, &model, "tokenizer-1"),
        base_key
    );

    let mut changed_id = model.clone();
    changed_id.encoder_id.push_str("-other");
    assert_ne!(
        EmbeddingCacheKey::new(&preprocessing_key, &changed_id, "tokenizer-1"),
        base_key
    );
    let mut changed_sha = model.clone();
    changed_sha.encoder_sha256 = sha256_hex(b"other encoder artifact");
    assert_ne!(
        EmbeddingCacheKey::new(&preprocessing_key, &changed_sha, "tokenizer-1"),
        base_key
    );
    let mut changed_version = model.clone();
    changed_version.encoder_version = "1.0.1".to_owned();
    assert_ne!(
        EmbeddingCacheKey::new(&preprocessing_key, &changed_version, "tokenizer-1"),
        base_key
    );
    let mut changed_runtime = model.clone();
    changed_runtime.runtime = "cpython-3.12.17-homework-model".to_owned();
    assert_ne!(
        EmbeddingCacheKey::new(&preprocessing_key, &changed_runtime, "tokenizer-1"),
        base_key
    );
    assert_ne!(
        EmbeddingCacheKey::new(&preprocessing_key, &model, "tokenizer-2"),
        base_key
    );
}

#[test]
fn embedding_key_invalidates_on_resolved_device_without_changing_preprocessing_key() {
    let (prepared, context) = prepare_with(standard_submissions(), |_| {});
    let identity = CacheIdentity::new(prepared.scope(), &context);
    let preprocessing_key = identity.preprocessing_key(content_sha(&prepared, "a"));
    let mut base_model = actual_model_identity();
    base_model.device = Some("cpu".to_owned());
    let base_key = EmbeddingCacheKey::new(&preprocessing_key, &base_model, "tokenizer-1");

    for device in [Some("cuda"), Some("mps"), None] {
        let mut changed = base_model.clone();
        changed.device = device.map(str::to_owned);
        assert_ne!(
            EmbeddingCacheKey::new(&preprocessing_key, &changed, "tokenizer-1"),
            base_key,
            "resolved device change must invalidate the embedding cache key"
        );
    }
    assert_eq!(
        identity.preprocessing_key(content_sha(&prepared, "a")),
        preprocessing_key,
        "resolved device must not change the preprocessing cache key"
    );
    let repeated_key = CacheIdentity::new(prepared.scope(), &context)
        .preprocessing_key(content_sha(&prepared, "a"));
    assert_eq!(
        repeated_key, preprocessing_key,
        "resolved device is not part of analysis-context identity"
    );
}

#[test]
fn per_run_caches_reuse_entries_without_cloning_or_global_state() {
    let (prepared, context) = prepare_with(standard_submissions(), |_| {});
    let identity = CacheIdentity::new(prepared.scope(), &context);
    let content = content_sha(&prepared, "a");
    let preprocessing_key = identity.preprocessing_key(content);
    let preprocessing = Rc::new(PreprocessedFile::new(vec![
        "first chunk".to_owned(),
        "second chunk".to_owned(),
    ]));
    let mut preprocessing_cache = PreprocessingCache::new();
    assert!(preprocessing_cache.is_empty());
    preprocessing_cache.insert(preprocessing_key.clone(), Rc::clone(&preprocessing));
    let hit = preprocessing_cache
        .get(&preprocessing_key)
        .expect("cached preprocessing should hit for the exact key");
    assert!(
        Rc::ptr_eq(&preprocessing, &hit),
        "preprocessing cache hit must reuse the shared entry without cloning"
    );
    assert_eq!(preprocessing_cache.len(), 1);
    let other_key = identity.preprocessing_key(sha256_hex(b"other content"));
    assert!(preprocessing_cache.get(&other_key).is_none());
    assert!(
        PreprocessingCache::new().get(&preprocessing_key).is_none(),
        "cache entries must not persist across runs"
    );

    let model = actual_model_identity();
    let embedding_key = EmbeddingCacheKey::new(&preprocessing_key, &model, "tokenizer-1");
    let vectors = Rc::new(EmbeddedVectors::new(vec![Rc::new(vec![0.25_f32, 0.75])]));
    let mut embedding_cache = EmbeddingCache::new();
    assert!(embedding_cache.is_empty());
    embedding_cache.insert(embedding_key.clone(), Rc::clone(&vectors));
    let hit = embedding_cache
        .get(&embedding_key)
        .expect("cached embeddings should hit for the exact key");
    assert!(
        Rc::ptr_eq(&vectors, &hit),
        "embedding cache hit must reuse shared vectors without cloning"
    );
    assert_eq!(embedding_cache.len(), 1);
    let other_embedding_key = EmbeddingCacheKey::new(&other_key, &model, "tokenizer-1");
    assert!(embedding_cache.get(&other_embedding_key).is_none());
    assert!(
        EmbeddingCache::new().get(&embedding_key).is_none(),
        "embedding cache entries must not persist across runs"
    );
}

#[cfg(feature = "python")]
#[test]
fn actual_embedded_encoder_identity_is_part_of_embedding_key() {
    use homework_core::embedding::{ArtifactSpec, EmbeddedModel, EncoderSpec};
    use homework_core::model::ModelBoundary;
    use std::path::Path;

    let (prepared, context) = prepare_with(standard_submissions(), |_| {});
    let preprocessing_key = CacheIdentity::new(prepared.scope(), &context)
        .preprocessing_key(content_sha(&prepared, "a"));
    let encoder_path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../model/artifacts/encoder.json");
    let spec = ArtifactSpec::new(
        encoder_path,
        "homework-model-hashed-ngram-shared-encoder@1.0.0",
        "02122716a4911ea0a8d3482be57588d2793c3983e12f914e9b4e7f4c1be4cbf2",
    )
    .expect("pinned encoder artifact spec is valid");
    let model =
        EmbeddedModel::load_encoder(EncoderSpec::Hashing(spec)).expect("real embedded encoder loads");
    let actual_identity = model.verified_identity();
    let base_key = EmbeddingCacheKey::new(&preprocessing_key, &actual_identity, "tokenizer-1");

    let mut changed_identity = actual_identity.clone();
    changed_identity.encoder_version.push_str("-other");
    assert_ne!(
        EmbeddingCacheKey::new(&preprocessing_key, &changed_identity, "tokenizer-1"),
        base_key
    );
    assert_ne!(
        EmbeddingCacheKey::new(&preprocessing_key, &actual_identity, "tokenizer-2"),
        base_key
    );
}
