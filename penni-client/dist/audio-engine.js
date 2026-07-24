(function () {
    const state = { context: null, node: null, ready: false, init: null, current: null, next: null, position: 0 };

    function emit(detail) {
        window.dispatchEvent(new CustomEvent("penni-audio-event", { detail }));
    }

    async function ensure() {
        if (state.ready) return;
        if (state.init) return state.init;
        if (!window.AudioContext || !window.AudioWorkletNode || !window.AudioDecoder || !window.penniAudioCore) {
            throw new Error("WebCodecs audio engine unavailable");
        }
        state.init = (async () => {
            state.context = new AudioContext();
            await state.context.audioWorklet.addModule(new URL("audio-worklet.js", document.baseURI));
            state.node = new AudioWorkletNode(state.context, "penni-audio-processor", {
                numberOfInputs: 0, numberOfOutputs: 1, outputChannelCount: [2],
            });
            state.node.connect(state.context.destination);
            state.node.port.onmessage = ({ data }) => {
                if (data.type === "progress") state.position = data.position;
                emit(data);
            };
            state.ready = true;
            emit({ type: "ready" });
        })();
        try { await state.init; } finally { state.init = null; }
    }

    function post(message, transfer) {
        if (state.node) state.node.port.postMessage(message, transfer || []);
    }

    function codecFor(url, contentType) {
        const value = (contentType || url).toLowerCase();
        if (value.includes("flac") || value.endsWith(".flac")) return "flac";
        if (value.includes("mpeg") || value.includes("mp3") || value.endsWith(".mp3")) return "mp3";
        return null;
    }

    function configureDecoder(session, first) {
        if (session.decoder) return;
        const rate = session.framer.sampleRate() || first.sampleRate;
        const channels = session.framer.channels() || first.channels;
        if (!rate || !channels) throw new Error("audio metadata unavailable");
        const config = { codec: session.codec, sampleRate: rate, numberOfChannels: channels };
        const description = session.framer.description();
        if (description) config.description = description;
        if (!AudioDecoder.isConfigSupported) throw new Error("AudioDecoder support probe unavailable");
        session.decoder = new AudioDecoder({
            output: data => outputAudio(session, data),
            error: error => emit({ type: "error", message: String(error), trackId: session.trackId, generation: session.generation }),
        });
        session.decoder.configure(config);
    }

    function outputAudio(session, data) {
        const channels = [];
        const frames = data.numberOfFrames;
        const planar = data.format && data.format.includes("planar");
        for (let channel = 0; channel < data.numberOfChannels; channel++) {
            const samples = new Float32Array(frames);
            try {
                data.copyTo(samples, { planeIndex: planar ? channel : 0 });
            } catch (_) {
                data.copyTo(samples, { format: "f32-planar", planeIndex: channel });
            }
            channels.push(samples);
        }
        data.close();
        const inputRate = session.sampleRate || state.context.sampleRate;
        const outputRate = state.context.sampleRate;
        const normalized = inputRate === outputRate ? channels : channels.map(channel =>
            window.penniAudioCore.resampleChannel(channel, inputRate, outputRate));
        post({ type: "pcm", trackId: session.trackId, generation: session.generation,
            channels: normalized, frames: normalized[0].length }, normalized.map(channel => channel.buffer));
    }

    async function decode(message, slot) {
        const session = { ...message, slot, decoder: null, codec: null, framer: null, stopped: false };
        try {
            const response = await fetch(message.url);
            if (!response.ok || !response.body) throw new Error("audio request failed: " + response.status);
            session.codec = codecFor(message.url, response.headers.get("content-type"));
            if (!session.codec) throw new Error("only FLAC and MP3 are supported by the WebCodecs path");
            session.framer = new window.penniAudioCore.AudioFramer(session.codec);
            post({ type: "begin", slot, trackId: session.trackId, generation: session.generation });
            const reader = response.body.getReader();
            while (!session.stopped) {
                const part = await reader.read();
                const result = session.framer.push(part.value || new Uint8Array());
                if (result.sampleRate) session.sampleRate = result.sampleRate;
                if (result.channels) session.channels = result.channels;
                for (const frame of result.frames) {
                    configureDecoder(session, result);
                    session.decoder.decode(new EncodedAudioChunk({ type: "key", timestamp: session.timestamp || 0, data: frame }));
                    session.timestamp = (session.timestamp || 0) + Math.round(1_000_000 * (session.codec === "mp3" ? 1152 : 4096) / session.sampleRate);
                }
                if (part.done) break;
            }
            if (!session.stopped) {
                const result = session.framer.finish();
                for (const frame of result.frames) {
                    configureDecoder(session, result);
                    session.decoder.decode(new EncodedAudioChunk({ type: "key", timestamp: session.timestamp || 0, data: frame }));
                }
                if (session.decoder) { await session.decoder.flush(); session.decoder.close(); }
                post({ type: "end", trackId: session.trackId, generation: session.generation });
            }
        } catch (error) {
            if (!session.stopped) emit({ type: "error", trackId: session.trackId, generation: session.generation, message: String(error) });
        }
        return session;
    }

    window.penniAudio = {
        install() { ensure().then(() => {}).catch(error => emit({ type: "error", message: String(error) })); },
        start: async message => {
            await ensure();
            if (state.current) state.current.stopped = true;
            if (state.next) state.next.stopped = true;
            post({ type: "reset" });
            state.position = message.offset || 0;
            state.current = decode(message, "current");
            if (message.nextTrackId && message.nextUrl) {
                state.next = decode({ trackId: message.nextTrackId, url: message.nextUrl, generation: message.generation }, "next");
            }
            if (message.playing) await window.penniAudio.play();
        },
        queueNext: message => {
            if (state.next) state.next.stopped = true;
            state.next = decode(message, "next");
        },
        play: async () => { await ensure(); await state.context.resume(); post({ type: "play" }); },
        pause: () => post({ type: "pause" }),
        reset: () => { if (state.current) state.current.stopped = true; if (state.next) state.next.stopped = true; post({ type: "reset" }); },
        volume: value => post({ type: "volume", value }),
        post: message => post(message),
        position: 0,
    };
})();
