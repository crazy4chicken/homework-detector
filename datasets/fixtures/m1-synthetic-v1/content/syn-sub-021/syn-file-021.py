# Synthetic code sample K1 (current-year, generated fixture content).
# This helper is reused from an authorized prior-year example with permission.

def bucket_scores(scores):
    buckets = {"low": [], "mid": [], "high": []}
    for score in scores:
        if score < 40:
            buckets["low"].append(score)
        elif score < 75:
            buckets["mid"].append(score)
        else:
            buckets["high"].append(score)
    return buckets


def main():
    sample = [12, 55, 80, 39]
    print(bucket_scores(sample))
