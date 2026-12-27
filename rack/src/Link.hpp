#pragma once
// The memory Leviathan and Rack share. docs/LINK_FORMAT.md describes it, and
// crates/leviathan-app/src/rack_link.rs is the other end.

#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <memory>
#include <string>
#include <vector>

#ifdef _WIN32
#include <windows.h>
#else
#include <fcntl.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>
#endif

namespace leviathan {

constexpr uint32_t MAGIC = 0x4b52564c; // "LVRK", little endian
constexpr uint32_t VERSION = 2;
constexpr int LANES = 8;
constexpr int CV_INPUTS = 4;
constexpr uint64_t OUT_FRAMES = 8192;
constexpr int OUT_WORDS = 44;
constexpr uint64_t RETURN_FRAMES = 8192;
constexpr int RETURN_WORDS = 8 + CV_INPUTS;

enum Header {
	H_MAGIC = 0,
	H_VERSION = 1,
	H_SESSION = 4,
	H_RATE = 5,
	H_BLOCK = 6,
	H_OWNER = 8,
	H_RACK_RATE = 9,
	H_RACK_BLOCK = 10,
	H_PLAY = 11,
	H_RESET = 12,
	H_OPTIONS = 13,
	H_OWN_DELAY = 14,
	OUT_WRITE = 32,
	RETURN_WRITE = 48,
	OUT_RING = 64,
};
constexpr size_t RETURN_RING = OUT_RING + OUT_FRAMES * OUT_WORDS;
constexpr size_t TOTAL_BYTES = (RETURN_RING + RETURN_FRAMES * RETURN_WORDS) * 4;

static_assert(sizeof(std::atomic<uint32_t>) == 4 && sizeof(std::atomic<uint64_t>) == 8, "atomics must be plain words");

inline float toFloat(uint32_t bits) {
	float value;
	std::memcpy(&value, &bits, 4);
	return std::isfinite(value) ? value : 0.f;
}

inline uint32_t toBits(float value) {
	uint32_t bits;
	std::memcpy(&bits, &value, 4);
	return bits;
}

inline std::string linkPath() {
	auto variable = [](const char* name) {
		const char* value = std::getenv(name);
		return std::string(value ? value : "");
	};
	std::string path = variable("LEVIATHAN_RACK_LINK");
	if (!path.empty())
		return path;
#ifdef _WIN32
	char folder[MAX_PATH + 1] = {};
	if (!GetTempPathA(sizeof(folder), folder))
		return "";
	return std::string(folder) + "leviathan-rack-2.link";
#else
	for (const char* name : {"XDG_RUNTIME_DIR", "TMPDIR", "HOME"}) {
		std::string folder = variable(name);
		if (!folder.empty())
			return folder + "/leviathan-rack-2.link";
	}
	return "";
#endif
}

/** The mapped file, created on first use. All access is atomic. */
struct Shared {
	uint8_t* memory = nullptr;

	~Shared() {
		if (!memory)
			return;
#ifdef _WIN32
		UnmapViewOfFile(memory);
#else
		munmap(memory, TOTAL_BYTES);
#endif
	}

	std::atomic<uint32_t>& word(size_t index) const {
		return reinterpret_cast<std::atomic<uint32_t>*>(memory)[index];
	}
	std::atomic<uint64_t>& position(size_t index) const {
		return *reinterpret_cast<std::atomic<uint64_t>*>(memory + index * 4);
	}

	/** Shared by every module in this Rack. Null if the file can't be made. Call off the audio thread. */
	static std::shared_ptr<Shared> open() {
		static std::weak_ptr<Shared> current;
		if (std::shared_ptr<Shared> shared = current.lock())
			return shared;
		auto shared = std::make_shared<Shared>();
		shared->memory = map(linkPath());
		if (!shared->memory)
			return nullptr;
		uint32_t magic = shared->word(H_MAGIC).load(std::memory_order_acquire);
		if (magic == 0) {
			shared->word(H_VERSION).store(VERSION, std::memory_order_relaxed);
			shared->word(H_MAGIC).store(MAGIC, std::memory_order_release);
		}
		else if (magic != MAGIC || shared->word(H_VERSION).load(std::memory_order_relaxed) != VERSION) {
			return nullptr;
		}
		// Touch every page here, so the audio thread never waits for one.
		for (size_t i = 0; i < TOTAL_BYTES / 4; i += 1024)
			shared->word(i).load(std::memory_order_relaxed);
		current = shared;
		return shared;
	}

private:
	static uint8_t* map(const std::string& path) {
		if (path.empty())
			return nullptr;
#ifdef _WIN32
		HANDLE file = CreateFileA(path.c_str(), GENERIC_READ | GENERIC_WRITE,
			FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_ALWAYS, FILE_ATTRIBUTE_TEMPORARY, nullptr);
		if (file == INVALID_HANDLE_VALUE)
			return nullptr;
		void* view = nullptr;
		LARGE_INTEGER size;
		if (GetFileSizeEx(file, &size) && (size.QuadPart == 0 || size.QuadPart == (LONGLONG) TOTAL_BYTES)) {
			// Mapping an empty file at this size extends it with zeros.
			if (HANDLE mapping = CreateFileMappingA(file, nullptr, PAGE_READWRITE, 0, (DWORD) TOTAL_BYTES, nullptr)) {
				view = MapViewOfFile(mapping, FILE_MAP_ALL_ACCESS, 0, 0, TOTAL_BYTES);
				CloseHandle(mapping);
			}
		}
		CloseHandle(file);
		return static_cast<uint8_t*>(view);
#else
		int file = ::open(path.c_str(), O_RDWR | O_CREAT | O_CLOEXEC | O_NOFOLLOW, 0600);
		if (file < 0)
			return nullptr;
		void* view = MAP_FAILED;
		struct stat info;
		if (fstat(file, &info) == 0 && S_ISREG(info.st_mode)
			&& (info.st_size == (off_t) TOTAL_BYTES || (info.st_size == 0 && ftruncate(file, TOTAL_BYTES) == 0)))
			view = mmap(nullptr, TOTAL_BYTES, PROT_READ | PROT_WRITE, MAP_SHARED, file, 0);
		::close(file);
		return view == MAP_FAILED ? nullptr : static_cast<uint8_t*>(view);
#endif
	}
};

/** Reads one ring a steady distance behind its writer.
At equal sample rates it steps whole frames, so audio and CV arrive unchanged. If the two audio devices
drift apart it bends its speed by 0.1% until the distance is right again. */
struct Follower {
	static constexpr double BEND = 0.001;
	static constexpr uint32_t LARGEST_TARGET = 4096;

	uint64_t position = 0;
	double fraction = 0;
	bool live = false;
	bool waiting = true;
	uint32_t target = 1024;
	uint32_t longer = 0;
	uint32_t dropouts = 0;

	enum Step {
		/** The writer has gone, or never started. */
		GONE,
		/** Nothing to play yet: hold. */
		HOLD,
		/** `position` moved on; frames `first` to `position` are new. */
		MOVED,
	};
	uint64_t first = 0;

	/** Frames of distance to keep, plus what past dropouts showed is needed. */
	void setTarget(uint32_t frames) {
		if (frames != target) {
			target = frames;
			longer = 0;
			restart = true;
		}
	}
	/** A new writer: play nothing the last one left behind. */
	void begin(uint64_t write) {
		// Session ownership can change a block before the first new sample.
		// Treat the current count as stale until this writer advances it.
		lastWrite = write;
		stalled = UINT32_MAX;
		live = false;
		waiting = true;
		longer = 0;
		restart = true;
	}
	uint32_t distance() const {
		return std::min(target + longer, LARGEST_TARGET);
	}

	/** `ahead` more frames than usual stay readable past `position`, for looking ahead. */
	Step step(uint64_t write, uint64_t ring, double ratio, uint32_t rate, uint32_t block, uint32_t lookahead) {
		if (write == lastWrite) {
			if (stalled < UINT32_MAX)
				stalled++;
		}
		else {
			if (stalled > rate / 4 || restart) {
				position = write;
				fraction = 0;
				waiting = true;
				restart = false;
			}
			stalled = 0;
			lastWrite = write;
		}
		live = stalled <= rate / 4;
		if (!live)
			return GONE;
		uint64_t ahead = write - position;
		if (ahead > ring - ring / 8) {
			// Too far behind, or the count went backwards: skip to the target.
			position = write > distance() ? write - distance() : 0;
			first = position;
			fraction = 0;
			settle();
			hasReference = false;
			waiting = false;
			return write > position + lookahead + 4 ? MOVED : HOLD;
		}
		if (waiting) {
			if (ahead < std::max<uint64_t>(distance(), lookahead + 8))
				return HOLD;
			waiting = false;
			hasReference = false;
			settle();
		}
		else if (ahead < lookahead + 4 + std::ceil(ratio)) {
			// Ran dry: wait for a longer cushion, without losing a frame.
			waiting = true;
			longer = std::min(distance() + distance() / 2, LARGEST_TARGET) - std::min(target, LARGEST_TARGET);
			dropouts++;
			return HOLD;
		}

		double bend = (correction > 0 ? BEND : correction < 0 ? -BEND : 0) * ratio;
		fraction += ratio + bend;
		uint64_t whole = (uint64_t) fraction;
		first = position + 1;
		position += whole;
		fraction -= whole;
		if (correction != 0) {
			correction -= bend;
			if (correction * bend <= 0) {
				// Finish on a whole frame at equal rates, so audio passes unchanged again.
				if (ratio != 1) {
					settle();
				}
				else if (fraction < BEND || fraction > 1 - BEND) {
					if (fraction > 0.5)
						position++;
					fraction = 0;
					settle();
				}
				else {
					correction = bend * 0.5;
				}
			}
			return MOVED;
		}
		sum += ahead;
		if (++count >= rate) {
			double mean = sum / count;
			if (!hasReference) {
				reference = mean;
				hasReference = true;
			}
			else if (std::fabs(mean - reference) > std::max(block, 96u)) {
				correction = mean - reference;
			}
			sum = 0;
			count = 0;
		}
		return MOVED;
	}

private:
	uint32_t stalled = UINT32_MAX;
	uint64_t lastWrite = 0;
	bool restart = false;
	bool hasReference = false;
	double reference = 0;
	double sum = 0;
	uint32_t count = 0;
	double correction = 0;

	void settle() {
		correction = 0;
		sum = 0;
		count = 0;
	}
};

/** Holds audio back while the notes that go with it travel to hardware and return. */
struct AudioDelay {
	static constexpr int CHANNELS = 2 + LANES * 2;
	static constexpr size_t LENGTH = 32768;
	static constexpr int FADE = 512;
	std::vector<float> data = std::vector<float>(LENGTH * CHANNELS);
	size_t written = 0;
	size_t from = 0, to = 0;
	int fade = 0;

	/** Start a sample. A new length crosses over, so moving it doesn't click. */
	void begin(size_t samples) {
		samples = std::min(samples, LENGTH - 1);
		if (!fade && samples != to) {
			from = to;
			to = samples;
			fade = FADE;
		}
	}
	float process(int channel, float value) {
		data[written % LENGTH * CHANNELS + channel] = value;
		float out = tap(channel, to);
		return fade ? out + (tap(channel, from) - out) * fade / FADE : out;
	}
	void end() {
		written++;
		if (fade)
			fade--;
	}
	void clear() {
		written = 0;
	}

private:
	float tap(int channel, size_t samples) const {
		return samples > written ? 0.f : data[(written - samples) % LENGTH * CHANNELS + channel];
	}
};

/** Times pulses from GATE 1 through hardware and back into IN L. */
struct RoundTrip {
	enum Result { NONE, RUNNING, DONE, NO_RETURN, TOO_NOISY, UNSTEADY, TOO_LONG };
	static constexpr int PULSES = 5;
	Result result = NONE;
	uint32_t samples = 0;

	void start() {
		result = RUNNING;
		phase = LISTEN;
		clock = still = 0;
		low = high = 0.f;
		pulse = returned = 0;
	}

	/** One sample. Returns the voltage for GATE 1. */
	float process(float input, float rate) {
		uint32_t time = clock++;
		if (phase == LISTEN) {
			low = time ? std::min(low, input) : input;
			high = time ? std::max(high, input) : input;
			if (time < rate * 0.25f)
				return 0.f;
			middle = (low + high) / 2;
			threshold = std::max(0.1f, (high - low) * 1.5f);
			if (threshold > 2.5f)
				result = TOO_NOISY;
			next(SETTLE);
			return 0.f;
		}
		bool loud = std::fabs(input - middle) > threshold;
		if (phase == SETTLE) {
			// The last pulse, or the drum it hit, must have died away.
			still = loud ? 0 : still + 1;
			if (still > rate * 0.05f)
				next(PULSE);
			else if (time > rate * 2)
				result = UNSTEADY;
			return 0.f;
		}
		if (loud && time > 0) {
			times[returned++] = time;
			finish(rate);
		}
		else if (time > rate * 0.3f) {
			finish(rate);
		}
		return time < rate * 0.005f ? 10.f : 0.f;
	}

private:
	enum Phase { LISTEN, SETTLE, PULSE } phase = LISTEN;
	uint32_t clock = 0, still = 0;
	float low = 0, high = 0, middle = 0, threshold = 0;
	int pulse = 0, returned = 0;
	uint32_t times[PULSES] = {};

	void next(Phase to) {
		phase = to;
		clock = still = 0;
	}
	void finish(float rate) {
		next(SETTLE);
		if (++pulse < PULSES)
			return;
		std::sort(times, times + returned);
		if (returned < PULSES - 1)
			result = returned ? UNSTEADY : NO_RETURN;
		else if (times[returned - 1] - times[0] > rate * 0.001f)
			result = UNSTEADY;
		else if (times[returned / 2] > rate * 0.1f)
			result = TOO_LONG;
		else {
			samples = times[returned / 2];
			result = DONE;
		}
	}
};

/** Four-point interpolation; returns `b` itself at fraction zero. */
inline float interpolate(float a, float b, float c, float d, float t) {
	if (t == 0.f)
		return b;
	float slope = 0.5f * (c - a);
	float bend = a - 2.5f * b + 2.f * c - 0.5f * d;
	float curve = 0.5f * (d - a) + 1.5f * (b - c);
	return ((curve * t + bend) * t + slope) * t + b;
}

} // namespace leviathan
