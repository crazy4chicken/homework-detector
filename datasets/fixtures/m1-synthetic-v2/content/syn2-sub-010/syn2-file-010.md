# Synthetic lab notebook M2 (generated fixture content)

## Setup

The bench was moved away from the window before we began. The following shared section appears in both notebooks as our common measurement note.

A period estimate is the mean of five timings: each timing records ten swings, so the result is divided by ten.

```python
def period_from_swings(readings):
    mean = sum(readings) / len(readings)
    return mean / 10
```

My individual note describes how we checked the stopwatch against the wall clock.
