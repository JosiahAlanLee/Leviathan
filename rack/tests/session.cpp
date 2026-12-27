// SPDX-License-Identifier: BSD-3-Clause
// Run with tests/session.sh. Exercise the module outputs without a Rack window.
#include "../src/Leviathan.cpp"
#include <cassert>

rack::Plugin* pluginInstance = nullptr;

static void checkSession(bool disconnect, int lead) {
	Leviathan m;
	assert(m.shared);
	auto& s = *m.shared;
	Module::ProcessArgs args{};
	args.sampleRate = 48000;
	args.sampleTime = 1.f / args.sampleRate;
	auto& mix = m.outputs[Leviathan::MIX_L_OUTPUT];
	mix.channels = 1;
	auto& gate = m.outputs[Leviathan::GATE_OUTPUT];
	uint64_t frame = s.position(OUT_WRITE).load();
	int tick = 0;
	auto receive = [&] { m.receive(args, tick++ % 64 == 0); };
	auto publish = [&](bool active) {
		const size_t base = OUT_RING + (frame % OUT_FRAMES) * OUT_WORDS;
		s.word(base).store(toBits(active ? 0.5f : 0.f));
		s.word(base + 38).store(active ? 1u | (1u << 16) : 0u);
		s.position(OUT_WRITE).store(++frame);
		receive();
	};
	s.word(H_RATE).store(48000);
	s.word(H_SESSION).store(42);
	for (int i = 0; i < 4096; ++i)
		publish(true);
	assert(mix.getVoltage() > 0.f && gate.getVoltage() > 0.f);
	m.resetPulse.trigger(1e-3f);
	if (disconnect) {
		s.word(H_SESSION).store(0);
		for (int i = 0; i < 96000; ++i)
			receive();
	}
	s.word(H_SESSION).store(65);
	for (int i = 0; i < lead + 4096; ++i) {
		if (i < lead)
			receive();
		else
			publish(false);
		assert(mix.getVoltage() == 0.f);
		assert(gate.getVoltage() == 0.f);
		assert(m.outputs[Leviathan::RUN_OUTPUT].getVoltage() == 0.f);
		assert(m.outputs[Leviathan::RESET_OUTPUT].getVoltage() == 0.f);
	}
	for (int i = 0; i < 4096; ++i)
		publish(true);
	assert(mix.getVoltage() > 0.f && gate.getVoltage() > 0.f);
}

int main() {
	for (bool disconnect : {false, true})
		for (int lead : {0, 256})
			checkSession(disconnect, lead);
}
