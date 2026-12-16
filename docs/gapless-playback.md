# Gapless playback

The WebCodecs audio path overlaps preparation of adjacent tracks. When playback
starts, `audio-engine.js` fetches and decodes the selected track and, when one is
available, the next track at the same time. Decoded PCM is sent to separate
`current` and `next` queues in `audio-worklet.js`.

The AudioWorklet renders audio in fixed-size quanta. When the current track has
ended and its queued PCM is exhausted, it reports that track as finished and
promotes the queued next track. If PCM for that track is already buffered, it
continues rendering within the same quantum, with no silent samples between the
tracks. This is a hard handoff; the player does not crossfade.

Prefetching reduces the chance of a gap but cannot guarantee one. Network
latency, decoder startup, or a slow stream can leave the next queue empty when
the current track ends. In that case the worklet keeps the next track active and
the playback clock running. The output is silent until PCM arrives, then playback
resumes. If there is no queued next track, playback stops after the current
track.

These transitions are covered by the Node built-in test suite at
`penni-client/tests/audio-worklet.test.js`. Run it from the repository root with
`node --test penni-client/tests/audio-worklet.test.js`.
