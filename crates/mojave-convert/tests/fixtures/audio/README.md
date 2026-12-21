# Synthetic audio fixtures

Copied unchanged from `vault-engine` revision `f4ca1e8`,
`tests/fixtures/sound/` (SPEC-010 sections 6.10 and 8.9). Each is a tone
computed for that project and encoded by its stated encoder command; none
is game or third-party audio. Offset-addressed hex: `<offset>: <bytes>`.

- `tone-a-mono-22050.ogg.hex`, `click-mono-22050.ogg.hex`: Ogg Vorbis,
  mono, 22,050 Hz (the same format, so they chain).
- `tone-b-mono-44100.ogg.hex`: Ogg Vorbis, mono, 44,100 Hz (another rate:
  a chain with it is refused).
- `tone-c-mono-22050.mp3.hex`: MPEG-2 Layer III, mono, 22,050 Hz.

The voice emitter's tests (`src/world/voice.rs`) read them.
