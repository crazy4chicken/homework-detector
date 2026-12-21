# Synthetic code sample B2 (generated fixture content).

def summarize(words):
    counts = {}
    for word in words:
        key = word.lower()
        counts[key] = counts.get(key, 0) + 1
    return counts


def average_length(texts):
    if not texts:
        return 0.0
    return sum(len(text) for text in texts) / len(texts)
