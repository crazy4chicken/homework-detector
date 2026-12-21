# Synthetic code sample K2 (prior-year authorized archive, generated fixture content).
# Reuse of this helper is permitted by the synthetic course policy.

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

# Prior-year caller used larger sample lists.
