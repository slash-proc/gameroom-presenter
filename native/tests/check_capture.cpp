// Decode actual Opus packets and export H.264 for the system decoder check.
#include <array>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <opus/opus_multistream.h>
int main(int argc, char **argv) {
  if (argc != 3) return 2;
  FILE *input = fopen(argv[1], "rb"), *video = fopen(argv[2], "wb");
  if (!input || !video) return 2;
  const unsigned char mapping[]{0, 1};
  int error;
  OpusMSDecoder *decoder = opus_multistream_decoder_create(48000, 2, 1, 1, mapping, &error);
  if (!decoder || error != OPUS_OK) return 3;
  uint8_t header[32];
  std::array<uint8_t, 4 * 1024 * 1024> payload{};
  std::array<float, 5760 * 2> samples{};
  double energy = 0;
  unsigned audio = 0, frames = 0;
  while (fread(header, 1, 32, input) == 32) {
    if (memcmp(header, "GSW1", 4)) return 4;
    unsigned size = 0;
    for (int i = 0; i < 4; ++i) size |= unsigned(header[12 + i]) << (8 * i);
    if (size > payload.size() || fread(payload.data(), 1, size, input) != size) return 5;
    if (header[5] == 1) { fwrite(payload.data(), 1, size, video); ++frames; }
    else {
      int count = opus_multistream_decode_float(decoder, payload.data(), size, samples.data(), 5760, 0);
      if (count != 480) return 6;
      for (int i = 0; i < count * 2; ++i) {
        if (!std::isfinite(samples[i])) return 7;
        energy += samples[i] * samples[i];
      }
      ++audio;
    }
  }
  opus_multistream_decoder_destroy(decoder);
  fclose(input); fclose(video);
  printf("Decoded %u Opus packets, energy %.3f; exported %u H.264 frames\n", audio, energy, frames);
  return frames >= 60 && audio >= 20 && energy > 0.1 ? 0 : 8;
}
