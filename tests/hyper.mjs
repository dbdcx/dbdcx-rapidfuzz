// The functions in Hyper: SQL on the hyperdb-wasm of the SDK, which installs the extension like an application does.

export default ({ sql, assertEqual }) => {
    describe('rapidfuzz in Hyper', () => {
        it('scores columns', async () => {
            const { rows } = await sql(`
                SELECT rapidfuzz_levenshtein_distance(a, b), rapidfuzz_partial_ratio(a, b)
                FROM (VALUES (1, 'kitten', 'sitting'), (2, 'a test', 'a test!'), (3, NULL, 'x')) AS t(i, a, b)
                ORDER BY i`);
            assertEqual(rows.map(([distance]) => distance), ['3', '1', null], 'the distances');
            assertEqual(Number(rows[1][1]), 100, 'a partial ratio');
        });

        it('takes options by name', async () => {
            const { rows } = await sql(`
                SELECT rapidfuzz_ratio(a, 'this is a test!', score_cutoff => 97)
                FROM (VALUES ('this is a test')) AS t(a)`);
            assertEqual(rows.map(([score]) => Number(score)), [0], 'a score below the cutoff');
        });

        it('returns JSON', async () => {
            const { rows } = await sql(`
                SELECT (rapidfuzz_extract_one(q, ARRAY['New York Jets', 'New York Giants', 'Dallas Cowboys']) ->> 'choice')
                FROM (VALUES ('cowboys')) AS t(q)`);
            assertEqual(rows, [['Dallas Cowboys']], 'the best match');
        });
    });
};
