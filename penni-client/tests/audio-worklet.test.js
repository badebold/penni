import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";
import test from "node:test";

const source = readFileSync(new URL("../dist/audio-worklet.js", import.meta.url), "utf8");

function createProcessor() {
    let Processor;
    class AudioWorkletProcessor {
        constructor() {
            this.port = { messages: [], postMessage(message) { this.messages.push(message); } };
        }
    }
    runInNewContext(source, {
        AudioWorkletProcessor,
        sampleRate: 8,
        registerProcessor(_name, processor) { Processor = processor; },
    });
    return new Processor();
}

function send(processor, data) {
    processor.handle(data);
}

function pcm(trackId, values) {
    const samples = Float32Array.from(values);
    return { type: "pcm", trackId, generation: 1, channels: [samples, samples], frames: samples.length };
}

function render(processor, frames) {
    const left = new Float32Array(frames);
    const right = new Float32Array(frames);
    processor.process([], [[left, right]]);
    return [...left];
}

test("switches to a buffered next track in the same render quantum", () => {
    const processor = createProcessor();
    send(processor, { type: "begin", slot: "current", trackId: "a", generation: 1 });
    send(processor, { type: "begin", slot: "next", trackId: "b", generation: 1 });
    send(processor, pcm("a", [1, 1]));
    send(processor, pcm("b", [2, 2, 2]));
    send(processor, { type: "end", trackId: "a", generation: 1 });
    send(processor, { type: "play" });

    assert.deepEqual(render(processor, 5), [1, 1, 2, 2, 2]);
    assert.equal(processor.port.messages.filter(message => message.type === "finished").length, 1);
});

test("keeps a late next track active and resumes when its PCM arrives", () => {
    const processor = createProcessor();
    send(processor, { type: "begin", slot: "current", trackId: "a", generation: 1 });
    send(processor, { type: "begin", slot: "next", trackId: "b", generation: 1 });
    send(processor, pcm("a", [1, 1]));
    send(processor, { type: "end", trackId: "a", generation: 1 });
    send(processor, { type: "play" });

    assert.deepEqual(render(processor, 4), [1, 1, 0, 0]);
    assert.equal(processor.current.trackId, "b");
    assert.equal(processor.playing, true);

    send(processor, pcm("b", [3, 3]));
    assert.deepEqual(render(processor, 2), [3, 3]);
});

test("stops after the final track when no next track was queued", () => {
    const processor = createProcessor();
    send(processor, { type: "begin", slot: "current", trackId: "a", generation: 1 });
    send(processor, pcm("a", [1]));
    send(processor, { type: "end", trackId: "a", generation: 1 });
    send(processor, { type: "play" });

    assert.deepEqual(render(processor, 2), [1, 0]);
    assert.equal(processor.current, null);
    assert.equal(processor.playing, false);
});
