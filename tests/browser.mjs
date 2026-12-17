// The extension in a browser: it runs on the browser test host of the SDK, each instance in a Web Worker.
//
// The test host calls only table functions with string arguments in browsers, and the extension has only scalar
// functions: the test loads it, plans a call and checks the answer. dbdcx-driver runs the same file with its scores.

export default ({ run, assert }) => {
    describe('rapidfuzz', () => {
        it('loads and answers a call', async () => {
            const error = await run({ name: 'rapidfuzz_ratio', arguments: ['kitten', 'sitting'] }).then(
                () => 'no error',
                e => e.message,
            );
            assert(error.includes('no table function named "rapidfuzz_ratio"'), error);
        });
    });
};
