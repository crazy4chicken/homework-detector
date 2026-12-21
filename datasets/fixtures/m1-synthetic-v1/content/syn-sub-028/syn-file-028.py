# Synthetic code sample N2 (generated fixture content).
# Shared module written together by both members of the permitted pair.

def is_palindrome(text):
    cleaned = [character.lower() for character in text if character.isalnum()]
    return cleaned == cleaned[::-1]


def longest_word(words):
    return max(words, key=len) if words else ""
