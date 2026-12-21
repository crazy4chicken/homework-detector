# Synthetic lab notebook M1 (generated fixture content)

## Setup

We timed a small pendulum for ten swings at each of five starting positions. A shared procedure paragraph and code block are reproduced in both notebooks.

A period estimate is the mean of five timings: each timing records ten swings, so the result is divided by ten.

```python
def period_from_swings(readings):
    mean = sum(readings) / len(readings)
    return mean / 10
```

Our own conclusion notes that the longest string gave the most stable result.
