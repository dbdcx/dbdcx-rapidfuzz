// The extension in browsers: it runs on the browser test host of the SDK, each instance in a Web Worker. The host binds
// the arguments to the parameters of dbdcx.yaml, as a database does: options left out are NULL, their defaults, and
// options are constants of the call. scores_test tests every function, with options, on dbdcx-driver.

const TEAMS = ['New York Jets', 'New York Giants', 'Dallas Cowboys'];

export default ({ scalar, assert, assertEqual }) => {
    const results = async (name, rows) => (await scalar({ name, rows })).results;
    const failure = (name, rows, constants) =>
        scalar({ name, rows, constants }).then(
            () => 'no error',
            e => e.message,
        );

    describe('rapidfuzz', () => {
        it('scores the ratios', async () => {
            const cases = [
                ['rapidfuzz_ratio', 'this is a test', 'this is a test!', 96.55172413793103],
                ['rapidfuzz_partial_ratio', 'this is a test', 'this is a test!', 100],
                ['rapidfuzz_token_sort_ratio', 'fuzzy wuzzy was a bear', 'wuzzy fuzzy was a bear', 100],
                ['rapidfuzz_wratio', 'this is a test', 'this is a new test!!!', 85.5],
            ];
            for (const [name, s1, s2, expected] of cases) {
                const [score] = await results(name, [[s1, s2]]);
                assertEqual(Number(score), expected, `${name}(${s1}, ${s2})`);
            }
        });

        it('scores the metrics, BigInt for counts', async () => {
            const distances = await results('rapidfuzz_levenshtein_distance', [
                ['kitten', 'sitting'],
                ['café', 'cafe'],
                [null, 'x'],
            ]);
            assertEqual(distances, ['3', '1', null], 'the Levenshtein distances, by characters');
            assertEqual(await results('rapidfuzz_hamming_distance', [['abc', 'abcde']]), ['2'], 'padded by default');
            const [similarity] = await results('rapidfuzz_jaro_winkler_normalized_similarity', [['martha', 'marhta']]);
            assertEqual(Number(similarity), 0.9611111111111111, 'the Jaro-Winkler similarity');
        });

        it('finds the edit operations', async () => {
            const [editops] = await results('rapidfuzz_levenshtein_editops', [['kitten', 'sitting']]);
            const expected = [
                { operation: 'replace', s1_pos: 0, s2_pos: 0 },
                { operation: 'replace', s1_pos: 4, s2_pos: 4 },
                { operation: 'insert', s1_pos: 6, s2_pos: 6 },
            ];
            assertEqual(JSON.parse(editops), expected, 'the edits of kitten to sitting');
        });

        it('extracts the best matches of lists', async () => {
            const best = await results('rapidfuzz_extract_one', [
                ['cowboys', TEAMS],
                ['giants', TEAMS],
                ['café', ['cafe', null, 'café']],
                ['zzz', null],
            ]);
            assertEqual(
                best[0],
                '{"choice":"Dallas Cowboys","score":83.07692307692308,"choice_index":3}',
                'the best match, as JSON',
            );
            assertEqual(JSON.parse(best[1]).choice_index, 2, 'the best match of giants');
            assertEqual(JSON.parse(best[2]).choice_index, 3, 'NULL choices keep their position');
            assertEqual(best[3], null, 'a NULL list');
            const [matches] = await results('rapidfuzz_extract', [['cowboys', TEAMS]]);
            const choices = JSON.parse(matches).map(match => match.choice_index);
            assertEqual(choices, [3, 1, 2], 'all matches, best first');
        });

        it('rejects arguments of other types', async () => {
            const number = await failure('rapidfuzz_ratio', [[1, 'a']]);
            assert(number.includes('argument 1 of rapidfuzz_ratio, s1, is Int64 and not Utf8'), number);
            const text = await failure('rapidfuzz_extract_one', [['cowboys', 'Dallas Cowboys']]);
            assert(text.includes('argument 2 of rapidfuzz_extract_one, choices, is Utf8 and not List'), text);
        });

        it('takes options as constants', async () => {
            const scores = async (name, rows, constants) => (await scalar({ name, rows, constants })).results;
            const pair = [['this is a test', 'this is a test!']];
            const [below] = await scores('rapidfuzz_ratio', pair, [97]);
            assertEqual(Number(below), 0, 'a score below the cutoff');
            const [above] = await scores('rapidfuzz_ratio', pair, [90]);
            assertEqual(Number(above), 96.55172413793103, 'a score above the cutoff');
            const kitten = [['kitten', 'sitting']];
            const weighted = await scores('rapidfuzz_levenshtein_distance', kitten, [null, null, 2]);
            assertEqual(weighted, ['5'], 'replace_cost := 2, the costs before it NULL');
            assertEqual(
                await scores('rapidfuzz_hamming_distance', [['karolin', 'kathrin']], [false]),
                ['3'],
                'pad := false',
            );
            const unpadded = await failure('rapidfuzz_hamming_distance', [['abc', 'abcde']], [false]);
            assert(unpadded.includes('with pad := false both strings must have the same length'), unpadded);
            const [matches] = await scores('rapidfuzz_extract', [['new york jets', TEAMS]], ['token_sort_ratio', 2]);
            assertEqual(JSON.parse(matches).map(match => match.choice_index), [1, 2], 'the best 2 by token_sort_ratio');
            const text = await failure('rapidfuzz_hamming_distance', [['a', 'b']], ['false']);
            assert(text.includes('argument 3 of rapidfuzz_hamming_distance, pad, is Utf8 and not Boolean'), text);
        });

        it('takes options only as constants', async () => {
            // The host converts the integer to the Double of score_cutoff, and the extension refuses a column
            const error = await failure('rapidfuzz_ratio', [['a', 'b', 50]]);
            assert(error.includes('rapidfuzz_ratio: score_cutoff must be a constant'), error);
        });
    });
};
