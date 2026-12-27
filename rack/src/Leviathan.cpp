#include "plugin.hpp"
#include "Link.hpp"
#include "sound-link.hpp"

using namespace rack;
using namespace leviathan;

namespace {

constexpr float AUDIO_VOLTS = 5.f;
constexpr float GAP_SECONDS = 1e-3f;

const std::vector<int> CLOCKS = {1, 2, 4, 8, 16, 24, 32};
const std::vector<int> LATENCIES_MS = {5, 10, 20, 40, 60};

struct LaneControl {
	uint32_t kind;
	uint32_t parameter;
	const char* name;
};
// Leviathan's control IDs: voice macros, then the lane's mixer strip.
const LaneControl LANE_CONTROLS[] = {
	{2, 0x001, "Macro 1"}, {2, 0x002, "Macro 2"}, {2, 0x003, "Macro 3"}, {2, 0x004, "Macro 4"},
	{2, 0x005, "Macro 5"}, {2, 0x006, "Macro 6"}, {2, 0x007, "Macro 7"}, {2, 0x008, "Macro 8"},
	{3, 0x800, "Level"}, {3, 0x801, "Pan"}, {3, 0x802, "Delay send"}, {3, 0x803, "FX send"},
};
constexpr uint32_t MORPH = 1u << 24 | 0x840;

uint32_t laneTarget(const LaneControl& control, int lane) {
	return control.kind << 24 | uint32_t(lane) << 16 | control.parameter;
}

std::string targetName(uint32_t target) {
	if (target == MORPH)
		return "Morph";
	for (int lane = 0; lane < LANES; lane++) {
		for (const LaneControl& control : LANE_CONTROLS) {
			if (laneTarget(control, lane) == target)
				return string::f("Lane %d %s", lane + 1, control.name);
		}
	}
	return "Nothing";
}

} // namespace

struct Leviathan : Module {
	enum ParamId { PLAY_PARAM, RESET_PARAM, PARAMS_LEN };
	enum InputId { PLAY_INPUT, RESET_INPUT, BUS_INPUT, RETURN_L_INPUT, RETURN_R_INPUT, CV_INPUT, INPUTS_LEN = CV_INPUT + CV_INPUTS };
	enum OutputId {
		CLOCK_OUTPUT, RESET_OUTPUT, RUN_OUTPUT, PITCH_OUTPUT, VELOCITY_OUTPUT, GATES_OUTPUT, BUS_OUTPUT,
		Z_OUTPUT, ROLL_OUTPUT, FEEDBACK_OUTPUT, LANES_L_OUTPUT, LANES_R_OUTPUT, MIX_L_OUTPUT, MIX_R_OUTPUT,
		GATE_OUTPUT, OUTPUTS_LEN = GATE_OUTPUT + LANES
	};
	enum LightId { PLAY_LIGHT, LINK_LIGHT, LIGHTS_LEN };

	enum BusMode { BUS_OFF, BUS_MUTES_AND_FILL, BUS_MUTES, BUS_VOICES };

	struct CvInfo : PortInfo {
		std::string getDescription() override {
			return "Moves: " + targetName(static_cast<Leviathan*>(module)->targets[portId - CV_INPUT]) + ". 0–10 V spans its range";
		}
	};

	// The menu and audio threads access these patch settings independently.
	static_assert(std::atomic<int>::is_always_lock_free && std::atomic<bool>::is_always_lock_free
		&& std::atomic<uint32_t>::is_always_lock_free, "Rack settings must be lock-free");
	std::atomic<int> clock{4};
	std::atomic<int> latencyMs{20};
	std::atomic<int> returnLane{1};
	std::atomic<int> busMode{BUS_MUTES_AND_FILL};
	std::atomic<bool> quiet{false};
	std::atomic<int> audioDelayUs{0};
	std::atomic<int> ownDelayUs{0};
	// One nibble per track, 0 = off, 1..8 = tracker lane. Publish an entire
	// preset at once so the audio thread never plays a half-applied split.
	static constexpr uint32_t DEFAULT_ROUTES = 0x654321;
	std::atomic<uint32_t> soundRoutes{DEFAULT_ROUTES};
	static int source(uint32_t routes, int track) {
		return (routes >> (4 * track)) & 15;
	}
	void assignTrack(int track, int lane) {
		if (track < 0 || track >= gorgon_sound::LANES || lane < 0 || lane > LANES)
			return;
		int shift = 4 * track;
		uint32_t old = soundRoutes.load();
		while (!soundRoutes.compare_exchange_weak(old, (old & ~(15u << shift)) | (uint32_t(lane) << shift))) {}
	}
	/** Machine ID for each of the instrument's tracks; -1 leaves it to the instrument. */
	std::atomic<int> machines[gorgon_sound::LANES] = {{-1}, {-1}, {-1}, {-1}, {-1}, {-1}};
	std::atomic<uint32_t> targets[CV_INPUTS] = {{MORPH}, {laneTarget(LANE_CONTROLS[0], 0)},
		{laneTarget(LANE_CONTROLS[0], 1)}, {laneTarget(LANE_CONTROLS[0], 2)}};

	std::shared_ptr<Shared> shared;
	uint32_t id;
	bool owner = false;
	uint64_t returnWrite = 0;
	uint64_t seenReturn = 0;
	uint32_t lastSession = 0;
	uint32_t returnStill = 0;

	Follower follower;
	AudioDelay audioDelay;
	RoundTrip roundTrip;
	gorgon_sound::Sound sounds[gorgon_sound::LANES];
	uint32_t previousRoutes = 0;
	bool soundGates[gorgon_sound::LANES] = {};
	bool moved = false;
	int64_t transport = 0;
	uint32_t cut[LANES] = {};
	bool resetHigh = false;
	bool busClockHigh = false;
	uint8_t busWord = 0;
	bool busValid = false;
	dsp::PulseGenerator resetPulse;
	dsp::BooleanTrigger playButton, resetButton;
	dsp::SchmittTrigger playTrigger, resetTrigger;
	dsp::ClockDivider slow;

	// For the display.
	std::atomic<bool> linked{false};
	std::atomic<bool> open{false};
	std::atomic<bool> running{false};
	std::atomic<bool> shadowed{false};
	std::atomic<float> bpm{0.f};
	std::atomic<uint32_t> place{0};
	std::atomic<float> latency{0.f};
	std::atomic<uint32_t> dropouts{0};
	std::atomic<bool> instrument{false};
	std::atomic<bool> measure{false};
	std::atomic<int> measured{RoundTrip::NONE};

	Leviathan() {
		config(PARAMS_LEN, INPUTS_LEN, OUTPUTS_LEN, LIGHTS_LEN);
		configButton(PLAY_PARAM, "Play / pause");
		configButton(RESET_PARAM, "Return to the start");
		configInput(PLAY_INPUT, "Play / pause trigger");
		configInput(RESET_INPUT, "Reset trigger");
		configInput(BUS_INPUT, "ByteBus");
		configInput(RETURN_L_INPUT, "Audio to Leviathan, left / mono");
		configInput(RETURN_R_INPUT, "Audio to Leviathan, right");
		for (int i = 0; i < CV_INPUTS; i++)
			configInput<CvInfo>(CV_INPUT + i, string::f("CV %d", i + 1));
		configOutput(CLOCK_OUTPUT, "Clock");
		configOutput(RESET_OUTPUT, "Reset");
		configOutput(RUN_OUTPUT, "Run");
		configOutput(PITCH_OUTPUT, "Pitch, 8 lanes (1 V/oct, C4 = 0 V)");
		configOutput(VELOCITY_OUTPUT, "Velocity, 8 lanes");
		configOutput(GATES_OUTPUT, "Gates, 8 lanes");
		configOutput(BUS_OUTPUT, "ByteBus (8 bits, clock on channel 9)");
		configOutput(Z_OUTPUT, "Z automation");
		configOutput(ROLL_OUTPUT, "Roll automation");
		configOutput(FEEDBACK_OUTPUT, "Feedback automation");
		configOutput(LANES_L_OUTPUT, "Lane audio left, 8 lanes");
		configOutput(LANES_R_OUTPUT, "Lane audio right, 8 lanes");
		configOutput(MIX_L_OUTPUT, "Mix left");
		configOutput(MIX_R_OUTPUT, "Mix right");
		for (int i = 0; i < LANES; i++)
			configOutput(GATE_OUTPUT + i, string::f("Gate %d", i + 1));
		slow.setDivision(64);
		id = random::u32() | 1;
		shared = Shared::open();
	}

	~Leviathan() {
		release();
	}

	void onRemove(const RemoveEvent& e) override {
		release();
	}

	void release() {
		uint32_t mine = id;
		if (shared && owner)
			shared->word(H_OWNER).compare_exchange_strong(mine, 0, std::memory_order_release);
		owner = false;
	}

	void onReset(const ResetEvent& e) override {
		Module::onReset(e);
		clock = 4;
		latencyMs = 20;
		returnLane = 1;
		busMode = BUS_MUTES_AND_FILL;
		quiet = false;
		audioDelayUs = 0;
		ownDelayUs = 0;
		soundRoutes = DEFAULT_ROUTES;
		for (auto& machine : machines)
			machine = -1;
		targets[0] = MORPH;
		for (int i = 1; i < CV_INPUTS; i++)
			targets[i] = laneTarget(LANE_CONTROLS[0], i - 1);
	}

	json_t* dataToJson() override {
		json_t* root = json_object();
		json_object_set_new(root, "clock", json_integer(clock));
		json_object_set_new(root, "latencyMs", json_integer(latencyMs));
		json_object_set_new(root, "returnLane", json_integer(returnLane));
		json_object_set_new(root, "busMode", json_integer(busMode));
		json_object_set_new(root, "quiet", json_boolean(quiet));
		json_object_set_new(root, "audioDelayUs", json_integer(audioDelayUs));
		json_object_set_new(root, "ownDelayUs", json_integer(ownDelayUs));
		uint32_t routes = soundRoutes.load();
		json_t* sources = json_array();
		for (int track = 0; track < gorgon_sound::LANES; track++)
			json_array_append_new(sources, json_integer(source(routes, track)));
		json_object_set_new(root, "soundLanes", sources);
		// Preserve representable banks for earlier versions of the module.
		for (int first = 0; first <= LANES - gorgon_sound::LANES; first++)
			if (routes == DEFAULT_ROUTES + first * 0x111111u)
				json_object_set_new(root, "soundFirst", json_integer(first));
		json_t* machineList = json_array();
		for (auto& machine : machines)
			json_array_append_new(machineList, json_integer(machine));
		json_object_set_new(root, "machines", machineList);
		json_t* list = json_array();
		for (uint32_t target : targets)
			json_array_append_new(list, json_integer(target));
		json_object_set_new(root, "cvTargets", list);
		return root;
	}

	void dataFromJson(json_t* root) override {
		auto number = [&](const char* key, std::atomic<int>& value, int low, int high) {
			json_t* item = json_object_get(root, key);
			if (json_is_integer(item))
				value = clamp((int) json_integer_value(item), low, high);
		};
		number("clock", clock, 1, 32);
		number("latencyMs", latencyMs, 5, 60);
		number("returnLane", returnLane, 1, LANES);
		number("busMode", busMode, BUS_OFF, BUS_VOICES);
		number("audioDelayUs", audioDelayUs, 0, 100000);
		number("ownDelayUs", ownDelayUs, 0, 250000);
		uint32_t routes = 0;
		if (json_t* sources = json_object_get(root, "soundLanes")) {
			for (int track = 0; track < gorgon_sound::LANES; track++) {
				// Missing or malformed assignments stay off.
				json_t* item = json_array_get(sources, track);
				auto lane = json_integer_value(item);
				if (json_is_integer(item) && lane >= 1 && lane <= LANES)
					routes |= uint32_t(lane) << (4 * track);
			}
		} else {
			auto first = json_integer_value(json_object_get(root, "soundFirst"));
			routes = DEFAULT_ROUTES + uint32_t(std::clamp<json_int_t>(first, 0, LANES - gorgon_sound::LANES)) * 0x111111u;
		}
		soundRoutes = routes;
		json_t* machineList = json_object_get(root, "machines");
		for (int i = 0; i < gorgon_sound::LANES; i++) {
			json_t* item = json_array_get(machineList, i);
			if (json_is_integer(item))
				machines[i] = clamp((int) json_integer_value(item), -1, 191);
		}
		quiet = json_is_true(json_object_get(root, "quiet"));
		json_t* list = json_object_get(root, "cvTargets");
		for (int i = 0; i < CV_INPUTS; i++) {
			json_t* item = json_array_get(list, i);
			if (json_is_integer(item))
				targets[i] = (uint32_t) json_integer_value(item);
		}
	}

	void process(const ProcessArgs& args) override {
		if (!shared)
			return;
		bool tick = slow.process();
		if (tick)
			claim(args);
		// Read every trigger, even when another module owns the inputs.
		bool play = playButton.process(params[PLAY_PARAM].getValue() > 0.f);
		play |= playTrigger.process(inputs[PLAY_INPUT].getVoltage(), 0.1f, 1.f);
		bool reset = resetButton.process(params[RESET_PARAM].getValue() > 0.f);
		reset |= resetTrigger.process(inputs[RESET_INPUT].getVoltage(), 0.1f, 1.f);
		if (owner) {
			if (play)
				shared->word(H_PLAY).fetch_add(1, std::memory_order_release);
			if (reset)
				shared->word(H_RESET).fetch_add(1, std::memory_order_release);
			send();
		}
		receive(args, tick);
		measureRoundTrip(args);
		sendSound(args, tick);
	}

	/** Plays a Machinemodule or Monomodule touching the right side, over Gorgon's public sound link. */
	void sendSound(const ProcessArgs& args, bool tick) {
		Module* right = rightExpander.module;
		bool known = right && right->model && right->model->plugin
			&& ((right->model->slug == "Machinemodule" && right->model->plugin->slug == "MachinemoduleRack")
				|| (right->model->slug == "Monomodule" && right->model->plugin->slug == "MonomoduleRack"));
		void* message = known ? right->leftExpander.producerMessage : nullptr;
		gorgon_sound::Header header;
		if (message)
			std::memcpy(&header, message, sizeof(header));
		bool ready = message && header.magic == gorgon_sound::MAGIC && header.version == gorgon_sound::VERSION
			&& header.bytes == sizeof(gorgon_sound::Packet);
		if (tick)
			instrument = ready;
		if (!ready)
			return;

		bool measuring = roundTrip.result == RoundTrip::RUNNING;
		gorgon_sound::Packet packet;
		packet.frame = args.frame;
		packet.transport = transport;
		packet.reset = outputs[RESET_OUTPUT].getVoltage();
		// Notes played live count too, so the link runs whenever Leviathan does.
		packet.moving = moved || measuring;
		fillTracks(packet, measuring);
		std::memcpy(message, &packet, sizeof(packet));
		right->leftExpander.requestMessageFlip();
	}

	void fillTracks(gorgon_sound::Packet& packet, bool measuring) {
		// Calibration must still reach track 1 even when its normal source is off.
		uint32_t routes = measuring ? 1u : soundRoutes.load(std::memory_order_relaxed);
		for (int i = 0; i < gorgon_sound::LANES; i++) {
			int selected = source(routes, i);
			// Release the old note before switching between two high gates.
			if (!selected || (soundGates[i] && selected != source(previousRoutes, i))) {
				soundGates[i] = false;
				sounds[i] = {};
				continue;
			}
			int lane = selected - 1;
			gorgon_sound::Lane& out = packet.lanes[i];
			out.gate = outputs[GATE_OUTPUT + lane].getVoltage();
			out.pitch = outputs[PITCH_OUTPUT].getVoltage(lane);
			out.velocity = measuring ? 1.f : clamp(outputs[VELOCITY_OUTPUT].getVoltage(lane) / 10.f, 0.f, 1.f);
			bool gate = out.gate > 0.f;
			if (gate && !soundGates[i] && !measuring)
				sounds[i] = readSound(lane);
			soundGates[i] = gate;
			if (!measuring)
				out.sound = sounds[i];
			out.sound.machine = machines[i];
		}
		previousRoutes = routes;
	}

	/** The locks of the note that starts now. Each frame carries one lane's, in turn. */
	gorgon_sound::Sound readSound(int lane) {
		gorgon_sound::Sound sound;
		for (uint64_t frame = follower.position; frame < follower.position + LANES; frame++) {
			auto word = [&](int i) {
				return shared->word(OUT_RING + (frame % OUT_FRAMES) * OUT_WORDS + i).load(std::memory_order_relaxed);
			};
			uint32_t head = word(41);
			if (!(head >> 31) || int(head >> 16 & 7) != lane)
				continue;
			sound.mask = head & 0xff;
			for (int slot = 0; slot < gorgon_sound::PARAMS; slot++)
				sound.values[slot] = std::min(word(42 + slot / 4) >> (slot % 4 * 8) & 0xff, 127u);
			break;
		}
		return sound;
	}

	/** Finds how late hardware comes back, and makes the audio outputs wait that long. */
	void measureRoundTrip(const ProcessArgs& args) {
		if (measure.exchange(false, std::memory_order_relaxed))
			roundTrip.start();
		if (roundTrip.result != RoundTrip::RUNNING)
			return;
		float pulse = roundTrip.process(inputs[RETURN_L_INPUT].getVoltageSum(), args.sampleRate);
		outputs[GATES_OUTPUT].setChannels(LANES);
		for (int lane = 0; lane < LANES; lane++) {
			outputs[GATE_OUTPUT + lane].setVoltage(lane ? 0.f : pulse);
			outputs[GATES_OUTPUT].setVoltage(lane ? 0.f : pulse, lane);
		}
		if (roundTrip.result == RoundTrip::DONE)
			audioDelayUs = (int) std::lround(roundTrip.samples * 1e6 / args.sampleRate);
		measured = roundTrip.result;
	}

	/** One module per computer sends to Leviathan. Take over if the last one has stopped. */
	void claim(const ProcessArgs& args) {
		uint64_t write = shared->position(RETURN_WRITE).load(std::memory_order_acquire);
		uint32_t holder = shared->word(H_OWNER).load(std::memory_order_acquire);
		if (owner && holder != id)
			owner = false;
		if (!owner) {
			returnStill = write == seenReturn ? returnStill + slow.getDivision() : 0;
			seenReturn = write;
			if (holder == 0 || returnStill > args.sampleRate) {
				owner = shared->word(H_OWNER).compare_exchange_strong(holder, id, std::memory_order_acq_rel);
				returnWrite = write;
				returnStill = 0;
			}
		}
		shadowed = !owner;
		if (!owner)
			return;
		shared->word(H_RACK_RATE).store((uint32_t) args.sampleRate, std::memory_order_relaxed);
		shared->word(H_RACK_BLOCK).store((uint32_t) APP->engine->getBlockFrames(), std::memory_order_relaxed);
		shared->word(H_OPTIONS).store(quiet ? 256 : 0, std::memory_order_relaxed);
		shared->word(H_OWN_DELAY).store(ownDelayUs, std::memory_order_relaxed);
	}

	void send() {
		if (shared->word(H_OWNER).load(std::memory_order_acquire) != id) {
			owner = false;
			return;
		}
		size_t base = RETURN_RING + (returnWrite % RETURN_FRAMES) * RETURN_WORDS;
		auto put = [&](int word, uint32_t bits) {
			shared->word(base + word).store(bits, std::memory_order_relaxed);
		};
		uint32_t flags = 0;
		float left = inputs[RETURN_L_INPUT].getVoltageSum() / AUDIO_VOLTS;
		float right = inputs[RETURN_R_INPUT].isConnected() ? inputs[RETURN_R_INPUT].getVoltageSum() / AUDIO_VOLTS : left;
		// Leviathan doesn't need to hear the measuring pulses.
		if ((inputs[RETURN_L_INPUT].isConnected() || inputs[RETURN_R_INPUT].isConnected()) && roundTrip.result != RoundTrip::RUNNING)
			flags |= 16;
		put(0, toBits(left));
		put(1, toBits(right));
		for (int i = 0; i < CV_INPUTS; i++) {
			if (inputs[CV_INPUT + i].isConnected())
				flags |= 1u << i;
			put(2 + i, toBits(inputs[CV_INPUT + i].getVoltage() / 10.f));
			put(8 + i, targets[i].load(std::memory_order_relaxed));
		}
		readBus();
		if (busValid)
			flags |= 32 | uint32_t(busWord) << 24;
		put(6, flags);
		put(7, returnLane | busMode << 4);
		// Publishing fails if another module moved the count: it has the inputs now.
		owner = shared->position(RETURN_WRITE).compare_exchange_strong(returnWrite, returnWrite + 1, std::memory_order_release, std::memory_order_relaxed);
		returnWrite++;
	}

	/** Eight channels are read all the time; a ninth is a clock that latches them. */
	void readBus() {
		Input& bus = inputs[BUS_INPUT];
		if (!bus.isConnected()) {
			busValid = false;
			busClockHigh = false;
			busWord = 0;
			return;
		}
		bool latch = true;
		if (bus.getChannels() > 8) {
			// Same thresholds as Rack's triggers, so noise can't clock twice.
			float volts = bus.getVoltage(8);
			bool high = busClockHigh ? volts > 0.1f : volts >= 1.f;
			latch = high && !busClockHigh;
			busClockHigh = high;
		}
		if (latch) {
			busWord = 0;
			for (int bit = 0; bit < 8 && bit < bus.getChannels(); bit++)
				busWord |= (bus.getVoltage(bit) >= 1.f) << bit;
			busValid = true;
		}
	}

	void receive(const ProcessArgs& args, bool tick) {
		uint32_t session = shared->word(H_SESSION).load(std::memory_order_acquire);
		uint64_t write = shared->position(OUT_WRITE).load(std::memory_order_acquire);
		uint32_t rate = shared->word(H_RATE).load(std::memory_order_relaxed);
		if (session != lastSession) {
			lastSession = session;
			follower.begin(write);
			silence(true);
		}
		Follower::Step step = Follower::GONE;
		uint32_t gap = 0;
		if (session && rate >= 8000 && rate <= 768000) {
			if (tick)
				follower.setTarget(rate * latencyMs / 1000);
			gap = std::max(1u, (uint32_t)(rate * GAP_SECONDS));
			step = follower.step(write, OUT_FRAMES, rate / (double) args.sampleRate,
				(uint32_t) args.sampleRate, std::min(shared->word(H_BLOCK).load(std::memory_order_relaxed), 2048u), gap);
		}
		if (tick) {
			linked = step != Follower::GONE;
			open = session != 0;
			latency = rate ? 1000.f * follower.distance() / rate : 0.f;
			dropouts = follower.dropouts;
			lights[LINK_LIGHT].setBrightness(linked);
			lights[PLAY_LIGHT].setBrightness(linked && running);
		}
		// A short gap in Leviathan's audio holds notes; only its end silences the instrument.
		moved = step != Follower::GONE;
		if (step != Follower::MOVED) {
			silence(step == Follower::GONE);
			return;
		}

		auto load = [&](uint64_t frame, int word) {
			return shared->word(OUT_RING + (frame % OUT_FRAMES) * OUT_WORDS + word).load(std::memory_order_relaxed);
		};
		uint64_t at = follower.position;
		// A note that restarts while its gate is open needs a gap before it. Looking
		// ahead lets the old note close early instead of the new one starting late.
		for (uint64_t frame = follower.first; frame <= at; frame++) {
			uint32_t restarts = load(frame + gap, 38) >> 8 & 0xff;
			for (int lane = 0; lane < LANES; lane++) {
				if (restarts >> lane & 1)
					cut[lane] = gap;
				else if (cut[lane])
					cut[lane]--;
			}
		}

		uint32_t flags = load(at, 38);
		bool run = flags >> 16 & 1;
		if (running && !run)
			transport++; // Stopping ends every note.
		running = run;
		uint32_t beat = load(at, 37);
		outputs[CLOCK_OUTPUT].setVoltage(run && (beat * (uint32_t) clock & 0xffff) < 0x8000 ? 10.f : 0.f);
		bool resetNow = flags >> 17 & 1;
		if (resetNow && !resetHigh)
			resetPulse.trigger(1e-3f);
		resetHigh = resetNow;
		outputs[RESET_OUTPUT].setVoltage(resetPulse.process(args.sampleTime) ? 10.f : 0.f);
		outputs[RUN_OUTPUT].setVoltage(run ? 10.f : 0.f);

		for (int lane = 0; lane < LANES; lane++) {
			float gate = (flags >> lane & 1) && !cut[lane] ? 10.f : 0.f;
			outputs[GATE_OUTPUT + lane].setVoltage(gate);
			outputs[GATES_OUTPUT].setVoltage(gate, lane);
			outputs[PITCH_OUTPUT].setVoltage(toFloat(load(at, 18 + lane)), lane);
			outputs[VELOCITY_OUTPUT].setVoltage(toFloat(load(at, 26 + lane)), lane);
			outputs[BUS_OUTPUT].setVoltage(flags >> (24 + lane) & 1 ? 10.f : 0.f, lane);
		}
		outputs[BUS_OUTPUT].setVoltage(flags >> 18 & 1 ? 10.f : 0.f, 8);
		setChannels();
		outputs[Z_OUTPUT].setVoltage(toFloat(load(at, 34)));
		outputs[ROLL_OUTPUT].setVoltage(toFloat(load(at, 35)));
		outputs[FEEDBACK_OUTPUT].setVoltage(toFloat(load(at, 36)));

		float t = follower.fraction;
		auto audio = [&](int word) {
			if (t == 0.f)
				return AUDIO_VOLTS * toFloat(load(at, word));
			return AUDIO_VOLTS * interpolate(toFloat(load(at - 1, word)), toFloat(load(at, word)),
				toFloat(load(at + 1, word)), toFloat(load(at + 2, word)), t);
		};
		audioDelay.begin((size_t) std::lround(audioDelayUs * 1e-6 * args.sampleRate));
		for (int side = 0; side < 2; side++) {
			Output& mix = outputs[MIX_L_OUTPUT + side];
			mix.setVoltage(audioDelay.process(side, mix.isConnected() ? audio(side) : 0.f));
		}
		for (int side = 0; side < 2; side++) {
			Output& lanes = outputs[LANES_L_OUTPUT + side];
			bool connected = lanes.isConnected();
			for (int lane = 0; lane < LANES; lane++) {
				int channel = 2 + lane * 2 + side;
				lanes.setVoltage(audioDelay.process(channel, connected ? audio(channel) : 0.f), lane);
			}
		}
		audioDelay.end();
		if (tick) {
			bpm = toFloat(load(at, 39));
			place = load(at, 40);
		}
	}

	void setChannels() {
		for (int id : {PITCH_OUTPUT, VELOCITY_OUTPUT, GATES_OUTPUT, LANES_L_OUTPUT, LANES_R_OUTPUT})
			outputs[id].setChannels(LANES);
		outputs[BUS_OUTPUT].setChannels(9);
	}

	/** Audio stops at once. Gates and clocks stop only when Leviathan has gone; pitch holds. */
	void silence(bool gone) {
		for (int id : {MIX_L_OUTPUT, MIX_R_OUTPUT})
			outputs[id].setVoltage(0.f);
		for (int id : {LANES_L_OUTPUT, LANES_R_OUTPUT})
			outputs[id].clearVoltages();
		if (!gone)
			return;
		audioDelay.clear();
		running = false;
		resetHigh = false;
		resetPulse.reset();
		for (int id : {CLOCK_OUTPUT, RESET_OUTPUT, RUN_OUTPUT})
			outputs[id].setVoltage(0.f);
		outputs[GATES_OUTPUT].clearVoltages();
		outputs[BUS_OUTPUT].setVoltage(0.f, 8);
		for (int lane = 0; lane < LANES; lane++) {
			outputs[GATE_OUTPUT + lane].setVoltage(0.f);
			cut[lane] = 0;
		}
	}
};

namespace {

const NVGcolor PALE = nvgRGB(0xdc, 0xe6, 0xea);
const NVGcolor SEA = nvgRGB(0x86, 0xc8, 0xe6);
const NVGcolor AMBER = nvgRGB(0xf0, 0xb4, 0x64);

constexpr float COLUMNS[] = {10.64f, 25.64f, 40.64f, 55.64f, 70.64f};
constexpr float ROWS[] = {46.f, 58.5f, 74.f, 85.5f, 97.f, 108.5f, 120.f};

struct Text : TransparentWidget {
	struct Line {
		Vec at;
		std::string text;
		float size;
		NVGcolor color;
		int align;
	};
	std::vector<Line> lines;

	void add(float x, float y, std::string text, NVGcolor color = PALE, float size = 9.f, int align = NVG_ALIGN_CENTER) {
		lines.push_back({mm2px(Vec(x, y)), text, size, color, align});
	}

	void draw(const DrawArgs& args) override {
		std::shared_ptr<window::Font> font = APP->window->loadFont(asset::system("res/fonts/DejaVuSans.ttf"));
		if (!font)
			return;
		nvgFontFaceId(args.vg, font->handle);
		nvgTextLetterSpacing(args.vg, 0.f);
		for (const Line& line : lines) {
			nvgFontSize(args.vg, line.size);
			nvgFillColor(args.vg, line.color);
			nvgTextAlign(args.vg, line.align | NVG_ALIGN_BASELINE);
			nvgText(args.vg, line.at.x, line.at.y, line.text.c_str(), nullptr);
		}
	}
};

struct Display : TransparentWidget {
	Leviathan* module = nullptr;

	void drawLayer(const DrawArgs& args, int layer) override {
		if (layer == 1) {
			std::shared_ptr<window::Font> font = APP->window->loadFont(asset::system("res/fonts/ShareTechMono-Regular.ttf"));
			if (font) {
				std::string top = "128.0 BPM", middle = "A01  ROW 01", bottom = "20 MS";
				if (module)
					read(top, middle, bottom);
				nvgFontFaceId(args.vg, font->handle);
				nvgTextLetterSpacing(args.vg, 0.f);
				nvgTextAlign(args.vg, NVG_ALIGN_LEFT | NVG_ALIGN_BASELINE);
				nvgFillColor(args.vg, SEA);
				nvgFontSize(args.vg, 15.f);
				nvgText(args.vg, 7.f, 17.f, top.c_str(), nullptr);
				nvgFontSize(args.vg, 12.f);
				nvgText(args.vg, 7.f, 31.5f, middle.c_str(), nullptr);
				nvgFillColor(args.vg, PALE);
				nvgFontSize(args.vg, 10.f);
				nvgText(args.vg, 7.f, 43.5f, bottom.c_str(), nullptr);
			}
		}
		Widget::drawLayer(args, layer);
	}

	int lastResult = RoundTrip::NONE;
	double resultUntil = 0;

	/** Progress, then the result for a few seconds. */
	bool readMeasurement(std::string& top, std::string& middle, std::string& bottom) {
		int result = module->measured;
		if (result != lastResult)
			resultUntil = system::getTime() + 6;
		lastResult = result;
		if (result == RoundTrip::NONE || (result != RoundTrip::RUNNING && system::getTime() > resultUntil))
			return false;
		bottom = "GATE 1 TO IN L";
		switch (result) {
			case RoundTrip::RUNNING: top = "MEASURING"; middle = "STOP THE SONG"; break;
			case RoundTrip::DONE: top = "ROUND TRIP"; middle = string::f("%.2f MS, SET", module->audioDelayUs / 1000.f); break;
			case RoundTrip::NO_RETURN: top = "NOT SET"; middle = "NOTHING BACK"; break;
			case RoundTrip::TOO_NOISY: top = "NOT SET"; middle = "INPUT NOISY"; break;
			case RoundTrip::TOO_LONG: top = "NOT SET"; middle = "OVER 100 MS"; break;
			default: top = "NOT SET"; middle = "UNSTEADY"; break;
		}
		return true;
	}

	void read(std::string& top, std::string& middle, std::string& bottom) {
		if (!module->shared) {
			top = "NO LINK FILE";
			middle = "SEE MANUAL";
			bottom = "";
			return;
		}
		if (readMeasurement(top, middle, bottom))
			return;
		if (!module->linked) {
			top = module->open ? "NO AUDIO" : "WAITING";
			middle = module->open ? "FROM LEVIATHAN" : "OPEN LEVIATHAN";
			bottom = "";
			return;
		}
		uint32_t place = module->place;
		uint32_t pattern = place >> 16;
		top = string::f("%.1f BPM", module->bpm.load());
		middle = string::f("%c%02u  ROW %02u", 'A' + pattern / 16 % 26, pattern % 16 + 1, (place & 0xffff) + 1);
		bottom = string::f("%.0f MS", module->latency.load());
		if (module->dropouts)
			bottom += string::f(", %u GAPS", module->dropouts.load());
		if (module->shadowed)
			bottom = "OUTPUTS ONLY";
	}
};

struct MachineQuantity : Quantity {
	std::atomic<int>* machine;
	int track;

	MachineQuantity(std::atomic<int>* machine, int track) : machine(machine), track(track) {}
	void setValue(float value) override {
		*machine = (int) std::lround(clamp(value, -1.f, 191.f));
	}
	float getValue() override { return *machine; }
	float getMinValue() override { return -1.f; }
	float getMaxValue() override { return 191.f; }
	float getDefaultValue() override { return -1.f; }
	std::string getLabel() override { return string::f("Track %d", track); }
	std::string getDisplayValueString() override {
		return *machine < 0 ? "the module's own machine" : string::f("machine %d", machine->load());
	}
	void setDisplayValueString(std::string text) override {
		char* end = nullptr;
		long value = std::strtol(text.c_str(), &end, 10);
		if (end != text.c_str())
			setValue(value);
	}
};

struct MachineSlider : ui::Slider {
	MachineSlider(std::atomic<int>* machine, int track) {
		quantity = new MachineQuantity(machine, track);
		box.size.x = 260.f;
	}
	~MachineSlider() {
		delete quantity;
	}
};

struct MillisecondQuantity : Quantity {
	std::atomic<int>* microseconds;
	std::string label;
	float most;

	MillisecondQuantity(std::atomic<int>* microseconds, std::string label, float most)
		: microseconds(microseconds), label(label), most(most) {}
	void setValue(float value) override {
		*microseconds = (int) std::lround(clamp(value, 0.f, most) * 1000.f);
	}
	float getValue() override { return *microseconds / 1000.f; }
	float getMaxValue() override { return most; }
	int getDisplayPrecision() override { return 4; }
	std::string getLabel() override { return label; }
	std::string getUnit() override { return " ms"; }
};

struct MillisecondSlider : ui::Slider {
	MillisecondSlider(std::atomic<int>* microseconds, std::string label, float most) {
		quantity = new MillisecondQuantity(microseconds, label, most);
		box.size.x = 260.f;
	}
	~MillisecondSlider() {
		delete quantity;
	}
};

struct LeviathanWidget : ModuleWidget {
	LeviathanWidget(Leviathan* module) {
		setModule(module);
		setPanel(createPanel(asset::plugin(pluginInstance, "res/Leviathan.svg")));
		addChild(createWidget<ScrewBlack>(Vec(RACK_GRID_WIDTH, 0)));
		addChild(createWidget<ScrewBlack>(Vec(box.size.x - 2 * RACK_GRID_WIDTH, 0)));
		addChild(createWidget<ScrewBlack>(Vec(RACK_GRID_WIDTH, RACK_GRID_HEIGHT - RACK_GRID_WIDTH)));
		addChild(createWidget<ScrewBlack>(Vec(box.size.x - 2 * RACK_GRID_WIDTH, RACK_GRID_HEIGHT - RACK_GRID_WIDTH)));

		Text* text = new Text;
		text->box.size = box.size;
		addChild(text);
		text->add(5.f, 13.f, "Leviathan", SEA, 19.f, NVG_ALIGN_LEFT);

		Display* display = new Display;
		display->module = module;
		display->box.pos = mm2px(Vec(5.f, 18.f));
		display->box.size = mm2px(Vec(42.f, 17.f));
		addChild(display);

		addParam(createParamCentered<VCVButton>(mm2px(Vec(55.64f, 24.f)), module, Leviathan::PLAY_PARAM));
		addParam(createParamCentered<VCVButton>(mm2px(Vec(70.64f, 24.f)), module, Leviathan::RESET_PARAM));
		text->add(55.64f, 31.5f, "PLAY");
		text->add(70.64f, 31.5f, "RESET");
		addChild(createLightCentered<SmallLight<GreenLight>>(mm2px(Vec(55.64f, 34.5f)), module, Leviathan::PLAY_LIGHT));
		addChild(createLightCentered<SmallLight<BlueLight>>(mm2px(Vec(70.64f, 11.5f)), module, Leviathan::LINK_LIGHT));
		text->add(68.f, 12.7f, "LINK", PALE, 8.f, NVG_ALIGN_RIGHT);

		auto input = [&](int column, int row, int id, std::string label, NVGcolor color = PALE) {
			addInput(createInputCentered<PJ301MPort>(mm2px(Vec(COLUMNS[column], ROWS[row])), module, id));
			text->add(COLUMNS[column], ROWS[row] - 5.1f, label, color);
		};
		auto output = [&](int column, int row, int id, std::string label, NVGcolor color = SEA) {
			addOutput(createOutputCentered<PJ301MPort>(mm2px(Vec(COLUMNS[column], ROWS[row])), module, id));
			text->add(COLUMNS[column], ROWS[row] - 5.1f, label, color, 8.f);
		};
		input(0, 0, Leviathan::PLAY_INPUT, "PLAY");
		input(1, 0, Leviathan::RESET_INPUT, "RESET");
		input(2, 0, Leviathan::BUS_INPUT, "BUS IN", AMBER);
		input(3, 0, Leviathan::RETURN_L_INPUT, "IN L");
		input(4, 0, Leviathan::RETURN_R_INPUT, "IN R");
		for (int i = 0; i < CV_INPUTS; i++)
			input(i, 1, Leviathan::CV_INPUT + i, string::f("CV %d", i + 1));

		output(0, 2, Leviathan::CLOCK_OUTPUT, "CLOCK");
		output(1, 2, Leviathan::RESET_OUTPUT, "RESET");
		output(2, 2, Leviathan::RUN_OUTPUT, "RUN");
		output(3, 2, Leviathan::PITCH_OUTPUT, "V/OCT");
		output(4, 2, Leviathan::VELOCITY_OUTPUT, "VEL");
		for (int i = 0; i < LANES; i++)
			output(i % 4, 3 + i / 4, Leviathan::GATE_OUTPUT + i, string::f("GATE %d", i + 1));
		output(4, 3, Leviathan::GATES_OUTPUT, "GATES");
		output(4, 4, Leviathan::BUS_OUTPUT, "BUS OUT", AMBER);
		output(0, 5, Leviathan::Z_OUTPUT, "Z");
		output(1, 5, Leviathan::ROLL_OUTPUT, "ROLL");
		output(2, 5, Leviathan::FEEDBACK_OUTPUT, "FDBK");
		output(3, 5, Leviathan::LANES_L_OUTPUT, "LANES L");
		output(4, 5, Leviathan::LANES_R_OUTPUT, "LANES R");
		output(3, 6, Leviathan::MIX_L_OUTPUT, "MIX L");
		output(4, 6, Leviathan::MIX_R_OUTPUT, "MIX R");
	}

	void appendContextMenu(Menu* menu) override {
		Leviathan* module = getModule<Leviathan>();
		menu->addChild(new MenuSeparator);
		menu->addChild(createMenuLabel("From Leviathan"));
		menu->addChild(createSubmenuItem("Clock", string::f("%d per beat", module->clock.load()), [=](Menu* menu) {
			for (int clock : CLOCKS)
				menu->addChild(createCheckMenuItem(string::f("%d per beat", clock), "", [=] { return module->clock == clock; }, [=] { module->clock = clock; }));
		}));
		menu->addChild(createSubmenuItem("Latency", string::f("%d ms", module->latencyMs.load()), [=](Menu* menu) {
			for (int ms : LATENCIES_MS)
				menu->addChild(createCheckMenuItem(string::f("%d ms", ms), "", [=] { return module->latencyMs == ms; }, [=] { module->latencyMs = ms; }));
			menu->addChild(createMenuLabel("Grows by itself if audio drops out"));
		}));
		menu->addChild(new MenuSeparator);
		menu->addChild(createMenuLabel("Timing"));
		menu->addChild(new MillisecondSlider(&module->audioDelayUs, "LANES and MIX wait", 100.f));
		menu->addChild(createMenuItem("Measure hardware round trip", "GATE 1 to IN L", [=] { module->measure = true; }));
		menu->addChild(new MillisecondSlider(&module->ownDelayUs, "Leviathan's own output waits", 250.f));
		menu->addChild(createCheckMenuItem("Hear Leviathan only through Rack", "",
			[=] { return module->quiet.load(); }, [=] { module->quiet = !module->quiet.load(); }));

		menu->addChild(new MenuSeparator);
		menu->addChild(createMenuLabel(module->instrument ? "Machinemodule / Monomodule: linked" : "Machinemodule / Monomodule: place on the right"));
		menu->addChild(createSubmenuItem("Track routing", "", [=](Menu* menu) {
			static const std::vector<std::string> choices = {"Off", "Lane 1", "Lane 2", "Lane 3", "Lane 4", "Lane 5", "Lane 6", "Lane 7", "Lane 8"};
			for (int i = 0; i < gorgon_sound::LANES; i++)
				menu->addChild(createIndexSubmenuItem(string::f("Track %d", i + 1), choices,
					[=] { return Leviathan::source(module->soundRoutes.load(), i); },
					[=](size_t lane) { module->assignTrack(i, int(lane)); }));
			menu->addChild(new MenuSeparator);
			menu->addChild(createMenuLabel("Presets"));
			auto preset = [=](const std::string& label, uint32_t routes) {
				menu->addChild(createCheckMenuItem(label, "",
					[=] { return module->soundRoutes.load() == routes; },
					[=] { module->soundRoutes = routes; }));
			};
			preset("Split · lanes 1–4", 0x004321);
			preset("Split · lanes 5–8", 0x008765);
			preset("Lanes 1–6", Leviathan::DEFAULT_ROUTES);
			preset("Lanes 2–7", 0x765432);
			preset("Lanes 3–8", 0x876543);
			preset("All off", 0);
		}));
		menu->addChild(createSubmenuItem("Machines", "", [=](Menu* menu) {
			for (int i = 0; i < gorgon_sound::LANES; i++)
				menu->addChild(new MachineSlider(&module->machines[i], i + 1));
			menu->addChild(createMenuLabel("The instrument's own menu lists its machine IDs"));
		}));

		menu->addChild(new MenuSeparator);
		menu->addChild(createMenuLabel("To Leviathan"));
		menu->addChild(createSubmenuItem("IN L/R plays on", string::f("Lane %d", module->returnLane.load()), [=](Menu* menu) {
			for (int lane = 1; lane <= LANES; lane++)
				menu->addChild(createCheckMenuItem(string::f("Lane %d", lane), "", [=] { return module->returnLane == lane; }, [=] { module->returnLane = lane; }));
		}));
		static const std::vector<std::string> modes = {"Does nothing", "Mutes lanes 1–6, FILL on bit 7", "Mutes lanes 1–8", "Drives ByteBus voices"};
		menu->addChild(createIndexSubmenuItem("BUS IN", modes, [=] { return module->busMode.load(); }, [=](size_t mode) { module->busMode = mode; }));
		for (int i = 0; i < CV_INPUTS; i++) {
			menu->addChild(createSubmenuItem(string::f("CV %d", i + 1), targetName(module->targets[i]), [=](Menu* menu) {
				auto choice = [=](Menu* menu, uint32_t target, std::string name) {
					menu->addChild(createCheckMenuItem(name, "", [=] { return module->targets[i] == target; }, [=] { module->targets[i] = target; }));
				};
				choice(menu, 0, "Nothing");
				choice(menu, MORPH, "Morph");
				for (int lane = 0; lane < LANES; lane++) {
					menu->addChild(createSubmenuItem(string::f("Lane %d", lane + 1), "", [=](Menu* menu) {
						for (const LaneControl& control : LANE_CONTROLS)
							choice(menu, laneTarget(control, lane), control.name);
					}));
				}
			}));
		}
	}
};

} // namespace

Model* modelLeviathan = createModel<Leviathan, LeviathanWidget>("Leviathan");
