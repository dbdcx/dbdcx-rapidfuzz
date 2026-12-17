"""Writes tests/expected.json, the results of Python's rapidfuzz for random strings, which test the extension against
rapidfuzz-cpp: `uv run --with rapidfuzz==3.14.6 python3 tests/expected.py > tests/expected.json`. That version has
rapidfuzz-cpp 3.3.4, that of DuckDB's extension; later ones compute some cutoffs differently.

The strings have no U+0085 or U+00A0: Python passes strings of Latin-1 as bytes, for which rapidfuzz-cpp does not count
them as spaces, while the extension, like DuckDB's, compares code points."""

import json
import random
import struct
import sys

from rapidfuzz import fuzz
from rapidfuzz.distance import (
    DamerauLevenshtein,
    Hamming,
    Indel,
    Jaro,
    JaroWinkler,
    LCSseq,
    Levenshtein,
    OSA,
    Postfix,
    Prefix,
)

random.seed(20261218)

ALPHABETS = ["ab ", "abc  d", "kitten sitg", "aé日😀 ", "abcdefghijklmnopqrstuvwxyz  ", "東京タワー 　"]


def word(alphabet, length):
    return "".join(random.choice(alphabet) for _ in range(length))


def mutate(text, alphabet):
    chars = list(text)
    for _ in range(random.randint(0, max(1, len(chars) // 3))):
        operation = random.randrange(4)
        position = random.randint(0, len(chars))
        if operation == 0:
            chars.insert(position, random.choice(alphabet))
        elif chars and operation == 1:
            del chars[min(position, len(chars) - 1)]
        elif chars and operation == 2:
            chars[min(position, len(chars) - 1)] = random.choice(alphabet)
        elif chars:
            i = min(position, len(chars) - 2)
            if i >= 0:
                chars[i], chars[i + 1] = chars[i + 1], chars[i]
    return "".join(chars)


def pairs(count):
    result = [("", ""), ("", "a"), ("a", ""), ("kitten", "sitting"), ("this is a test", "this is a test!")]
    while len(result) < count:
        alphabet = random.choice(ALPHABETS)
        length = random.choice([random.randint(0, 12), random.randint(0, 40), random.randint(60, 150)])
        s1 = word(alphabet, length)
        kind = random.randrange(3)
        if kind == 0:
            s2 = mutate(s1, alphabet)
        elif kind == 1:
            s2 = word(alphabet, random.randint(0, 40))
        else:
            # A part of s1 with changes, for the partial ratios
            start = random.randint(0, len(s1))
            s2 = mutate(s1[start : start + random.randint(0, 20)], alphabet)
        if random.random() < 0.5:
            s1, s2 = s2, s1
        result.append((s1, s2))
    return result


RATIOS = {
    "ratio": fuzz.ratio,
    "partial_ratio": fuzz.partial_ratio,
    "token_sort_ratio": fuzz.token_sort_ratio,
    "partial_token_sort_ratio": fuzz.partial_token_sort_ratio,
    "token_set_ratio": fuzz.token_set_ratio,
    "partial_token_set_ratio": fuzz.partial_token_set_ratio,
    "token_ratio": fuzz.token_ratio,
    "partial_token_ratio": fuzz.partial_token_ratio,
    "wratio": fuzz.WRatio,
    "qratio": fuzz.QRatio,
}
FAMILIES = {
    "levenshtein": Levenshtein,
    "damerau_levenshtein": DamerauLevenshtein,
    "osa": OSA,
    "indel": Indel,
    "lcs_seq": LCSseq,
    "hamming": Hamming,
    "jaro": Jaro,
    "jaro_winkler": JaroWinkler,
    "prefix": Prefix,
    "postfix": Postfix,
}
INTEGER_FAMILIES = {"levenshtein", "damerau_levenshtein", "osa", "indel", "lcs_seq", "hamming", "prefix", "postfix"}
VARIANTS = ["distance", "similarity", "normalized_distance", "normalized_similarity"]


def scorers():
    """Every scorer: its name, whether its score is an integer, and a function of s1, s2, the options and the cutoff."""
    result = []
    for name, ratio in RATIOS.items():

        def ratio_score(s1, s2, options, cutoff, ratio=ratio):
            return ratio(s1, s2, score_cutoff=cutoff)

        result.append((f"rapidfuzz_{name}", False, ratio_score))
    for family, module in FAMILIES.items():
        for variant in VARIANTS:
            integer = family in INTEGER_FAMILIES and not variant.startswith("normalized")
            scorer = getattr(module, variant)

            def score(s1, s2, options, cutoff, scorer=scorer, family=family):
                kwargs = {}
                if family == "levenshtein":
                    kwargs["weights"] = tuple(options)
                elif family == "hamming":
                    kwargs["pad"] = options[0]
                elif family == "jaro_winkler":
                    kwargs["prefix_weight"] = options[0]
                return scorer(s1, s2, score_cutoff=cutoff, **kwargs)

            result.append((f"rapidfuzz_{family}_{variant}", integer, score))
    return result


def options(name, s1, s2):
    """The options of a call: those of DuckDB's defaults, or others that the scorer has."""
    if "_levenshtein_" in name and "damerau" not in name:
        weights = [[1, 1, 1], [1, 1, 1], [1, 3, 2], [2, 2, 1], [0, 0, 0], [3, 1, 5], [2, 2, 2], [1, 1, 3], [2, 2, 5]]
        return random.choice(weights)
    if "_hamming_" in name:
        return [len(s1) != len(s2) or random.random() < 0.5]
    if "_jaro_winkler_" in name:
        return [random.choice([0.1, 0.1, 0.0, 0.2, 0.25])]
    return []


def float32(value):
    """Python's rapidfuzz passes cutoffs as floats of 32 bits, so those of the tests are such floats."""
    return struct.unpack("f", struct.pack("f", value))[0]


def cutoff(integer, value, maximum):
    """A cutoff near the score, to test both sides of it."""
    if integer:
        return max(0, int(value) + random.choice([-1, 0, 0, 1]))
    if random.random() < 0.3:
        return float32(round(random.uniform(0, maximum), 2))
    return float32(min(maximum, max(0.0, value + random.choice([-1e-9, 0.0, 1e-9, -0.01, 0.01]) * maximum)))


def main():
    strings = pairs(60)
    scores = {}
    for name, integer, score in scorers():
        maximum = 100.0 if name.removeprefix("rapidfuzz_") in RATIOS else 1.0
        rows = []
        for index, (s1, s2) in enumerate(strings):
            opts = options(name, s1, s2)
            plain = score(s1, s2, opts, None)
            rows.append([index, opts, None, plain])
            c = cutoff(integer, plain, maximum)
            rows.append([index, opts, c, score(s1, s2, opts, c)])
        scores[name] = rows
    alignments = []
    for s1, s2 in strings:
        alignment = fuzz.partial_ratio_alignment(s1, s2)
        alignments.append(
            {
                "levenshtein_editops": [list(op) for op in Levenshtein.editops(s1, s2).as_list()],
                "levenshtein_opcodes": [list(op) for op in Levenshtein.opcodes(s1, s2).as_list()],
                "indel_editops": [list(op) for op in Indel.editops(s1, s2).as_list()],
                "indel_opcodes": [list(op) for op in Indel.opcodes(s1, s2).as_list()],
                "partial_ratio_alignment": [
                    alignment.score,
                    alignment.src_start,
                    alignment.src_end,
                    alignment.dest_start,
                    alignment.dest_end,
                ],
            }
        )
    extracts = []
    similarities = [(name, f) for name, f in RATIOS.items()] + [
        (f"{family}_normalized_similarity", module.normalized_similarity) for family, module in FAMILIES.items()
    ]
    for _ in range(60):
        query, _ = random.choice(strings)
        count = random.randint(0, 8)
        choices = [random.choice(strings)[random.randrange(2)] if random.random() > 0.1 else None for _ in range(count)]
        if choices and random.random() < 0.3:
            choices.append(mutate(query, "ab "))
        name, scorer = random.choice(similarities)
        maximum = 100.0 if name in RATIOS else 1.0
        c = random.choice([None, None, float32(round(random.uniform(0, maximum), 2))])
        top_k = random.choice([None, 1, 2, 3, 10])
        matches = []
        for index, choice in enumerate(choices):
            if choice is None:
                continue
            score = scorer(query, choice, score_cutoff=c or 0)
            if score >= (c or 0):
                matches.append([choice, score, index + 1])
        matches.sort(key=lambda match: (-match[1], match[2]))
        extracts.append([query, choices, name, c, top_k, matches[: top_k or 5]])
    expected = {"pairs": strings, "scores": scores, "alignments": alignments, "extracts": extracts}
    json.dump(expected, sys.stdout, ensure_ascii=False)


if __name__ == "__main__":
    main()
