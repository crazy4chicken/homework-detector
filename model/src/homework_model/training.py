"""Training protocol for model fitting on exchanged dataset splits."""

from __future__ import annotations

from collections.abc import Sequence
from typing import Protocol, TypeVar, runtime_checkable

from .dataset import DatasetExample

__all__ = ["Trainer"]

ModelT = TypeVar("ModelT", covariant=True)


@runtime_checkable
class Trainer(Protocol[ModelT]):
    """Fits and returns a model from adjudicated training examples."""

    def train(self, examples: Sequence[DatasetExample]) -> ModelT:
        """Fit using training-split examples only and return the model.

        Implementations must not fit on calibration or locked test examples,
        and must keep synthetic or augmented examples development-only
        (REQ-031). The fitted model exposes its pinned artifact provenance.
        """
        ...
