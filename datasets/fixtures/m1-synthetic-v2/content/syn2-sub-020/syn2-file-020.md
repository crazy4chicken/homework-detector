# Synthetic data report R2 (generated fixture content)

I used the same generator template as the other report to produce the appendix from the same schema.

```python
@dataclass(frozen=True)
class ReadingRow:
    sample_id: str
    sensor: str
    value: float
    valid: bool
```

My commentary compares the noon readings with the readings taken just after sunrise.
