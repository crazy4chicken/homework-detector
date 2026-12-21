//! Reference std-only implementation of the authorized ingestion port.

use crate::validation::validate_batch;
use crate::{
    AuthorizedIngestor, DatasetError, IngestedDataset, IngestionAuthorization, IngestionBatch,
};

/// Strict authorized-ingestion adapter for the typed REQ-027/REQ-028 boundary.
///
/// It accepts a batch only when the authorization scope covers every example
/// and every label carries a complete, traceable human adjudication with valid
/// raw-span references. Accepted values are preserved exactly; the ingestor
/// never normalizes labels, invents a hard-negative class, or derives a label
/// from a score.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AuthorizedDatasetIngestor;

impl AuthorizedIngestor for AuthorizedDatasetIngestor {
    fn ingest(
        &self,
        authorization: &IngestionAuthorization,
        batch: IngestionBatch,
    ) -> Result<IngestedDataset, DatasetError> {
        validate_batch(authorization, &batch.ontology_version, &batch.examples)?;
        Ok(IngestedDataset {
            authorization: authorization.clone(),
            ontology_version: batch.ontology_version,
            examples: batch.examples,
        })
    }
}
