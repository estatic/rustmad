# Search quality — diagnosis and results (2026-11-16)

A record of how search quality was found poor and fixed. Test library: `wikipedia_ru_physics` (Russian Wikipedia, physics; 8635 articles). The queries were Russian; English glosses are given.

Russian version: [docs/ru/search-quality.md](ru/search-quality.md).

## Symptom

Semantic search returned unrelated articles:
- "polypropylene pipes" → X-ray imaging, Lorentz force, electron diffraction (nothing about pipes).
- "how to cook borscht" (clearly off topic) → Karst sinkhole, Right-hand rule — score 0.788.
- "electric current" → first "Quantum dot" (0.832); "Electric current" itself was third.
- All scores were squeezed into 0.78–0.83 whatever the query.

## Root cause: noisy indexed text (NOT the model)

Measured: nomic-embed-text **tells clean Russian text apart**:
`cos(search_query: electric current, search_document: "Electric current is the directed motion…") = 0.828`
vs `cos(…, search_document: "Borscht is a beetroot soup…") = 0.639` → a gap of **+0.19**.

So the model works. The indexed chunks were **noise**: HTML→text extraction from ZIM pulled in infoboxes, tables and navigation. A snippet of the article "Newton": "Newton\n\nN, N\n\nQuantity\n\nforce\n\nSystem\n\nSI\n\nType\n\nderived…" — a flattened card, not prose. Noisy chunks embed "smeared", so everything looks like everything (~0.8).

The nomic prefixes were applied correctly (`search_document:` for documents, `search_query:` for queries) — not the cause.

## Fix (by priority)

1. **Clean text extraction** (`src/zim_reader.rs`): take the main article text; drop infoboxes (`table.infobox`), navigation, footnotes and references, service blocks. The main lever.
2. Re-index the library after the extraction fix.
3. (Optional) Chunk by paragraphs and headings instead of raw text.
4. (Optional, secondary) A multilingual embedding model (bge-m3 / multilingual-e5) — only if still needed after cleaning. Note: a different vector size means a new collection.

## Result after clean extraction (re-index 84fae0fb)

Index: 8635 articles, 61 205 chunks (about 7 per article, was about 10), 0 errors.
Model: nomic-embed-text (768), `top_k=5`.

| Query | 1st place | Score 1 / 5 |
|---|---|---|
| electric current | **Electric current** (was 3rd) | 0.843 / 0.817 |
| Ohm's law | Law (science); **Ohm's law** 2nd | 0.795 / 0.761 |
| quantum entanglement | **Quantum entanglement** | 0.850 / 0.814 |
| thermal conductivity | **Thermal conductivity** | 0.822 / 0.817 |
| how to cook borscht | Action (physical quantity) | 0.800 / 0.791 |

Conclusions:
- Ranking is fixed: the right article is first (3 of 4) or second (1 of 4).
- Scores are still squeezed (0.76–0.85). An off-topic query ("borscht", 0.800) cannot be told from an on-topic one by score. A "nothing found" threshold is not possible with nomic.
- Paragraph chunking was skipped: ranking is already right, and the squeezed scores are a property of the model, not of chunking.

## nomic-embed-text vs bge-m3

A separate collection with bge-m3 (1024), the same book. Top-3, score.

| Query | nomic | bge-m3 |
|---|---|---|
| electric current | 1st, 0.843 | 3rd, 0.725 (1st "Electromagnetic current", 0.818) |
| Ohm's law | 2nd, 0.786 | 1st, 0.631 |
| quantum entanglement | 1st, 0.850 | 1st, 0.728 |
| thermal conductivity | 1st, 0.822 | 2nd, 0.739 (tie with "Thermal diffusivity") |
| nuclear reactor | 1st | not in top-3 (1st "Fusion reactor", 0.774) |
| how to cook borscht (off topic) | 0.800 | 0.500 |

**Conclusions.**
- bge-m3 separates on-topic and off-topic: a gap of 0.13–0.32 (a "nothing found" threshold near 0.55 is possible). nomic has no gap.
- bge-m3 ranks worse: the right article is first for 2 of 5 topics; nomic — 4 of 5.
- Neither model meets the criterion "right article first AND gap ≥ 0.1". The main config stays on nomic.

**Next step.** Hybrid search: dense vector plus title and keyword matching (BM25). It fixes both problems: an exact title match ("Nuclear reactor") goes to the top, and a query with no word matches gets a low final score.

Note: both indexes held Wikipedia redirect stubs (`<meta refresh>`). Since the fix "follow in-ZIM meta-refresh redirect stubs" they are not indexed.

## Hybrid search

nomic-embed-text (`dense`) + BM25 (`bm25`, Snowball word stems, title ×3). Merged with RRF (k = 2). The score is normalised: 1.0 — first place in both lists; 0.5 — first place in one list only.
Re-index: 8635 articles, 60 191 chunks, 0 errors. Redirect stubs are no longer in the index.

| Query | Before (nomic only), top-3 | After (hybrid), top-3 |
|---|---|---|
| electric current | Electric current 0.843; Persistent current; Electric current | Electric current ×3 (0.567 / 0.562 / 0.476) |
| Ohm's law | Law (science); **Ohm's law** 2nd | **Ohm's law** 0.833; Law (science) 0.500 |
| quantum entanglement | Quantum entanglement; Hamiltonian mechanics; Quantum gate | Multipartite entanglement 0.625; Quantum entanglement 0.567 |
| thermal conductivity | Thermal conductivity; Equipartition theorem; Heat flux | Thermal conductivity ×2; Heat transfer |
| nuclear reactor | Nuclear reactor; **Bohr, Niels**; **a redirect stub** | Nuclear reactor ×3 |
| how to cook borscht (off topic) | 0.800 | ≤ 0.500 |

**Conclusions.**
- The right article is first for 5 of 6 on-topic queries (in the 6th it is second, after a narrower article with the same words). The noise left the top-3.
- An off-topic query has no word matches: its score is at most 0.5. On-topic queries score above 0.5. A "nothing found" threshold is score ≤ 0.5 (not turned on yet).
