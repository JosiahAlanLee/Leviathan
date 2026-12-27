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

static void checkRoutes() {
	Leviathan m;
	assert(m.shared);
	assert(m.soundRoutes == 0x654321);
	for (int first = 0; first <= 2; first++) {
		json_t* old = json_pack("{s:i}", "soundFirst", first);
		m.dataFromJson(old);
		json_decref(old);
		for (int i = 0; i < 6; i++)
			assert(m.source(m.soundRoutes, i) == first + i + 1);
	}
	auto load = [&](const char* text) {
		json_t* data = json_loads(text, 0, nullptr);
		assert(data);
		m.dataFromJson(data);
		json_decref(data);
	};
	load(R"({"soundFirst":2,"soundLanes":[8,0,9,-1,"5"]})");
	assert(m.soundRoutes == 8);
	m.assignTrack(1, 8); // Layer one lane on two machines.
	m.assignTrack(2, 3);
	m.assignTrack(5, 1);
	m.assignTrack(6, 7);
	m.assignTrack(1, 9);
	m.machines[0] = 16;
	m.machines[1] = 17;
	json_t* saved = m.dataToJson();
	m.soundRoutes = 0;
	m.dataFromJson(saved);
	json_decref(saved);
	assert(m.soundRoutes == 0x100388);
	auto& s = *m.shared;
	auto note = [&](int lane, uint32_t lock) {
		auto base = OUT_RING + ((m.follower.position + lane) % OUT_FRAMES) * OUT_WORDS;
		s.word(base+41).store(0x80000001u | (lane << 16));
		s.word(base+42).store(lock);
		m.outputs[Leviathan::GATE_OUTPUT + lane].setVoltage(10.f);
		m.outputs[Leviathan::PITCH_OUTPUT].setVoltage(lane * .25f, lane);
		m.outputs[Leviathan::VELOCITY_OUTPUT].setVoltage(lane + 1.f, lane);
	};
	auto sample = [&](bool measure = false) {
		gorgon_sound::Packet p;
		m.fillTracks(p, measure);
		return p;
	};
	for (int lane = 0; lane < 8; lane++)
		note(lane, 71 + lane);
	auto p = sample();
	for (int i = 0; i < 2; i++) {
		const auto& track = p.lanes[i];
		assert(track.gate == 10.f && track.pitch == 1.75f && track.velocity == .8f);
		assert(track.sound.machine == 16 + i && track.sound.mask == 1 && track.sound.values[0] == 78);
	}
	assert(p.lanes[2].sound.values[0] == 73 && p.lanes[5].sound.values[0] == 71);
	assert(p.lanes[3].gate == 0 && p.lanes[4].sound.mask == 0);
	m.assignTrack(0, 5);
	m.assignTrack(2, 0);
	auto released = sample();
	assert(released.lanes[0].gate == 0 && released.lanes[1].gate == 10 && released.lanes[2].gate == 0);
	auto switched = sample();
	assert(switched.lanes[0].gate == 10 && switched.lanes[0].sound.values[0] == 75);
	assert(switched.lanes[0].sound.machine == 16 && switched.lanes[2].gate == 0);
	m.soundRoutes = 0;
	auto silent = sample();
	for (const auto& t : silent.lanes)
		assert(!t.gate && !t.sound.mask);
	auto calibration = sample(true);
	assert(calibration.lanes[0].gate == 10 && calibration.lanes[1].gate == 0);
	for (auto routes : {0x004321u, 0x008765u}) {
		m.soundRoutes = 0;
		sample();
		m.soundRoutes = routes;
		auto split = sample();
		for (int i = 0; i < 6; i++)
			assert(split.lanes[i].gate == (i < 4 ? 10.f : 0.f));
	}
}

int main() {
	checkRoutes();
	for (bool disconnect : {false, true})
		for (int lead : {0, 256})
			checkSession(disconnect, lead);
}
