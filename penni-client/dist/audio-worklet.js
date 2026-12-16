class PenniAudioProcessor extends AudioWorkletProcessor {
    constructor() {
        super();
        this.current = null;
        this.next = null;
        this.playing = false;
        this.playRequested = false;
        this.volume = 1;
        this.frame = 0;
        this.port.onmessage = ({ data }) => this.handle(data);
    }

    handle(message) {
        switch (message.type) {
            case "begin": {
                const track = { trackId: message.trackId, generation: message.generation,
                    chunks: [], offset: 0, buffered: 0, ended: false,
                    played: Math.floor((message.offset || 0) * sampleRate) };
                if (message.slot === "next") this.next = track;
                else this.current = track;
                break;
            }
            case "pcm": {
                const track = this.find(message.trackId, message.generation);
                if (!track) break;
                track.chunks.push({ channels: message.channels, frames: message.frames });
                track.buffered += message.frames;
                this.maybeStart();
                break;
            }
            case "end": {
                const track = this.find(message.trackId, message.generation);
                if (track) track.ended = true;
                this.maybeStart();
                break;
            }
            case "play": this.playRequested = true; this.maybeStart(); break;
            case "pause": this.playRequested = false; this.playing = false; break;
            case "volume": this.volume = Math.max(0, Math.min(1, message.value)); break;
            case "retag":
                if (this.current && this.current.trackId === message.trackId) this.current.generation = message.generation;
                break;
            case "reset": this.current = null; this.next = null; this.playing = false; this.playRequested = false; break;
        }
    }

    find(trackId, generation) {
        if (this.current && this.current.trackId === trackId && this.current.generation === generation) return this.current;
        if (this.next && this.next.trackId === trackId && this.next.generation === generation) return this.next;
        return null;
    }

    maybeStart() {
        if (this.playRequested && this.current && (this.current.buffered >= sampleRate / 4 || this.current.ended)) {
            this.playing = true;
        }
    }

    finishCurrent() {
        const old = this.current;
        if (!old) return;
        this.port.postMessage({ type: "finished", trackId: old.trackId, generation: old.generation });
        if (this.next) {
            this.current = this.next;
            this.next = null;
            return;
        }
        this.current = null;
        this.playing = false;
    }

    process(_inputs, outputs) {
        const output = outputs[0];
        if (!output || !output.length) return true;
        for (const channel of output) channel.fill(0);
        this.maybeStart();
        if (!this.playing || !this.current) return true;

        let written = 0;
        while (written < output[0].length && this.current) {
            if (!this.current.chunks.length) {
                if (this.current.ended) this.finishCurrent();
                else break;
                continue;
            }
            const chunk = this.current.chunks[0];
            const amount = Math.min(output[0].length - written, chunk.frames - this.current.offset);
            for (let channel = 0; channel < output.length; channel++) {
                const source = chunk.channels[Math.min(channel, chunk.channels.length - 1)];
                if (!source) continue;
                const target = output[channel];
                for (let i = 0; i < amount; i++) target[written + i] = source[this.current.offset + i] * this.volume;
            }
            this.current.offset += amount;
            this.current.buffered -= amount;
            this.current.played += amount;
            written += amount;
            if (this.current.offset >= chunk.frames) {
                this.current.chunks.shift();
                this.current.offset = 0;
            }
        }

        this.frame += output[0].length;
        if (this.frame >= sampleRate / 4) {
            this.frame = 0;
            if (this.current) this.port.postMessage({ type: "progress", trackId: this.current.trackId,
                generation: this.current.generation, position: this.current.played / sampleRate });
        }
        return true;
    }
}

registerProcessor("penni-audio-processor", PenniAudioProcessor);
