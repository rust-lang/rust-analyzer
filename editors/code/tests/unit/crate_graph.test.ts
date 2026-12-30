import * as assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { runInNewContext } from "node:vm";

import type { Context } from ".";

function bundle(name: string) {
    return readFileSync(join(__dirname, "../../", name), "utf8");
}

// Exercise the actual browser bundle, without Node's module loader in the worker.
async function render(dot: string, simplify: boolean, reduced?: string) {
    const code = bundle("crate_graph_worker.js");
    type Result = { svg?: string; error?: string };
    let result: Result | undefined;
    await runInNewContext(code + "\nself.onmessage({ data });", {
        self: { postMessage: (message: Result) => (result = message) },
        data: { dot, simplify, reduced },
        crypto,
        TextDecoder,
        TextEncoder,
    });
    assert.ok(result);
    return result;
}

class Svg extends EventTarget {
    localName = "svg";
    querySelector = () => ({});
    append() {}
}

function openGraph(
    checked: boolean,
    data: string | { dot: string; reduced: string } = "digraph {}",
) {
    const input = { checked, onchange() {} };
    const status = { textContent: "", classList: { add() {}, remove() {} } };
    const timers = new Set<() => void>();
    const renders: unknown[] = [];
    const graph = { dataset: {}, replaceChildren: (svg: unknown) => renders.push(svg) };
    const workers: Worker[] = [];
    let copy!: (event: unknown) => void;
    class Worker {
        onmessage!: (event: { data: { svg: string } }) => void;
        terminated = false;
        simplify?: boolean;
        reduced?: string;
        postMessage(request: { simplify: boolean; reduced?: string }) {
            this.simplify = request.simplify;
            this.reduced = request.reduced;
            workers.push(this);
        }

        terminate() {
            this.terminated = true;
        }
    }

    const sandbox = {
        Worker,
        URL,
        fetch: () => ({ ok: true, blob: () => new Blob() }),
        navigator: { maxTouchPoints: 0 },
        document: {
            getElementById: (id: string) =>
                id === "graph-data" ? { textContent: JSON.stringify(data) } : graph,
            querySelector: (selector: string) => (selector === "input" ? input : status),
            createElementNS: () => new Svg(),
        },
        DOMParser: class {
            parseFromString = () => ({ documentElement: new Svg() });
        },
        window: {
            addEventListener(type: string, listener: typeof copy) {
                if (type === "copy") copy = listener;
            },
            setTimeout(fn: () => void) {
                timers.add(fn);
                return fn;
            },
        },
        clearTimeout: (fn: () => void) => timers.delete(fn),
    };
    runInNewContext(bundle("crate_graph.js"), sandbox, { microtaskMode: "afterEvaluate" });
    workers[0]!.onmessage({ data: { svg: "<svg/>" } });
    assert.equal(status.textContent, "");
    assert.equal(renders.length, 1);
    return { input, status, timers, renders, workers, copy };
}

async function testWebview(ctx: Context) {
    await ctx.suite("Crate graph webview", (suite) => {
        suite.addTest("copies the original DOT while displaying the server reduction", async () => {
            const dot = "digraph { a -> b; b -> c; a -> c; }";
            const reduced = "digraph { a -> b; b -> c; }";
            const { workers, copy } = openGraph(true, { dot, reduced });
            assert.equal(workers[0]!.reduced, reduced);
            let copied: string | undefined;
            copy({
                clipboardData: { setData: (_: string, text: string) => (copied = text) },
                preventDefault() {},
            });
            assert.equal(copied, dot);
        });

        suite.addTest("keeps the current view when a layout is cancelled", async () => {
            for (const checked of [true, false]) {
                const { input, status, timers, renders, workers } = openGraph(checked);
                input.checked = !checked;
                input.onchange();
                const pending = workers[1]!;
                const lateReply = pending.onmessage;
                input.checked = checked;
                input.onchange();
                lateReply({ data: { svg: "<svg/>" } });

                assert.ok(pending.terminated);
                assert.deepEqual(
                    workers.map((worker) => worker.simplify),
                    [checked, !checked],
                );
                assert.equal(timers.size, 0);
                assert.equal(renders.length, 1);
                assert.equal(status.textContent, "");
            }
        });

        suite.addTest("terminates a stalled layout and restores the displayed mode", async () => {
            const { input, status, timers, renders, workers } = openGraph(true);
            input.checked = false;
            input.onchange();
            assert.equal(timers.size, 1);
            const [timeout] = timers;
            timeout!();

            assert.ok(workers[1]!.terminated);
            assert.ok(input.checked);
            assert.equal(renders.length, 1);
            assert.match(status.textContent, /timed out/);
        });
    });
}

export async function getTests(ctx: Context) {
    await ctx.suite("Crate graph worker", (suite) => {
        suite.addTest("uses the server reduction only in simplified mode", async () => {
            const dot = "digraph { a -> b; }";
            const reduced = "digraph { x -> y; }";
            assert.match((await render(dot, true, reduced)).svg!, /<title>x&#45;&gt;y<\/title>/);
            assert.match((await render(dot, false, reduced)).svg!, /<title>a&#45;&gt;b<\/title>/);
        });

        suite.addTest("hides transitive edges only when requested", async () => {
            const dot = "digraph { a -> b; b -> c; a -> c; isolated; }";
            for (const simplify of [true, false]) {
                const { svg } = await render(dot, simplify);
                assert.ok(svg);
                assert.equal(svg.includes("<title>a&#45;&gt;c</title>"), !simplify);
                assert.equal(svg.match(/class="node"/g)?.length, 4);
                assert.equal(svg.match(/class="edge"/g)?.length, simplify ? 2 : 3);
            }
        });

        suite.addTest("handles cyclic graphs", async () => {
            const dot = "digraph { a -> b; b -> a; a -> a; }";
            for (const simplify of [true, false]) {
                const { svg } = await render(dot, simplify);
                assert.ok(svg);
                assert.equal(svg.match(/class="node"/g)?.length, 2);
            }
        });

        suite.addTest("reports invalid DOT", async () => {
            const result = await render("digraph {", true);
            assert.ok(result.error);
        });
    });
    await testWebview(ctx);
}
