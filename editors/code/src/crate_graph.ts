/// <reference lib="dom" />
// @ts-expect-error d3 is untyped
import { select, zoom, zoomIdentity } from "d3";

import type { ViewCrateGraphResult } from "./lsp_ext";

const graph = document.getElementById("graph")!;
const controls = document.getElementById("controls")!;
const statusElement = document.querySelector('[role="status"]')!;
const simplify = document.querySelector("input")!;
const data = JSON.parse(
    document.getElementById("graph-data")!.textContent!,
) as ViewCrateGraphResult;
const graphs = typeof data === "string" ? { dot: data } : data;

// Copy the server's DOT even when the displayed graph is simplified.
window.addEventListener("copy", (event) => {
    event.clipboardData?.setData("text/plain", graphs.dot);
    event.preventDefault();
});

function display(source: string) {
    const svg = new DOMParser().parseFromString(source, "image/svg+xml").documentElement;
    const group = svg.querySelector("g.graph");
    if (svg.localName !== "svg" || !group) {
        throw new Error("Invalid Graphviz output");
    }

    // Keep Graphviz's own transform intact when zooming.
    const viewport = document.createElementNS(svg.namespaceURI, "g");
    viewport.append(group);
    svg.append(viewport);
    graph.replaceChildren(svg);

    const behavior = zoom()
        .scaleExtent([0.1, Infinity])
        .on("zoom", ({ transform }: { transform: unknown }) => {
            viewport.setAttribute("transform", String(transform));
        });
    const selection = select(svg).call(behavior);
    window.onclick = (event) => {
        if (event.ctrlKey && !(event.target instanceof Node && controls.contains(event.target))) {
            selection.transition().duration(100).call(behavior.transform, zoomIdentity);
        }
    };
}

type LayoutResult = { svg: string } | { error: string };

let cancel: (() => void) | undefined;

function layout(source: Blob, requested: boolean, onResult: (result: LayoutResult) => void) {
    const url = URL.createObjectURL(source);
    let worker: Worker | undefined;

    function finish(result?: LayoutResult) {
        // A cancelled worker may already have queued a message.
        if (cancel !== finish) {
            return;
        }
        cancel = undefined;
        clearTimeout(timer);
        if (worker) {
            worker.onmessage = null;
            worker.onmessageerror = null;
            worker.onerror = null;
            worker.terminate();
        }
        URL.revokeObjectURL(url);
        if (result) {
            onResult(result);
        }
    }

    const timer = window.setTimeout(() => finish({ error: "Graph layout timed out" }), 30_000);
    cancel = finish;
    try {
        worker = new Worker(url);
        worker.onerror = (event) => {
            event.preventDefault();
            finish({ error: event.message || "Graph layout failed" });
        };
        worker.onmessageerror = () => finish({ error: "Graph layout failed" });
        worker.onmessage = ({ data }: MessageEvent<LayoutResult>) => finish(data);
        worker.postMessage({ ...graphs, simplify: requested });
    } catch (error) {
        finish({ error: String(error) });
    }
}

async function render() {
    // VS Code webviews only allow workers loaded from blob or data URLs.
    const response = await fetch(graph.dataset["workerUri"]!);
    if (!response.ok) {
        throw new Error(`Cannot load graph worker (${response.status})`);
    }
    const source = await response.blob();
    let displayed: boolean | undefined;
    function update() {
        cancel?.();
        const requested = simplify.checked;
        statusElement.classList.remove("error");
        if (requested === displayed) {
            statusElement.textContent = "";
            return;
        }
        statusElement.textContent = "Rendering…";
        layout(source, requested, (result) => {
            if ("svg" in result) {
                try {
                    display(result.svg);
                    displayed = requested;
                    statusElement.textContent = "";
                    return;
                } catch (error) {
                    result = { error: String(error) };
                }
            }
            if (displayed !== undefined) {
                simplify.checked = displayed;
            }
            statusElement.classList.add("error");
            statusElement.textContent = result.error;
        });
    }
    simplify.onchange = update;
    update();
}

void render().catch((error) => {
    simplify.disabled = true;
    statusElement.classList.add("error");
    statusElement.textContent = String(error);
});
