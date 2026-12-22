//! Reference std-only implementation of the dataset ingestion port.

use crate::validation::validate_batch;
use crate::{DatasetError, DatasetIngestor, DatasetScope, IngestedDataset, IngestionBatch};

/// Strict dataset-ingestion adapter for the typed REQ-027/REQ-028 boundary.
///
/// It accepts a batch only when the declared assignment/cohort grouping scope
/// covers every example and every label carries a complete, traceable human
/// adjudication with valid raw-span references. Accepted values are preserved
/// exactly; the ingestor never normalizes labels, invents a hard-negative
/// class, or derives a label from a score.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DefaultDatasetIngestor;

impl DatasetIngestor for DefaultDatasetIngestor {
    fn ingest(
        &self,
        scope: &DatasetScope,
        batch: IngestionBatch,
    ) -> Result<IngestedDataset, DatasetError> {
        validate_batch(scope, &batch.ontology_version, &batch.examples)?;
        Ok(IngestedDataset {
            scope: scope.clone(),
            ontology_version: batch.ontology_version,
            examples: batch.examples,
        })
    }
}
