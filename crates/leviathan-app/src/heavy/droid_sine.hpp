// SPDX-License-Identifier: BSD-3-Clause
// Match leviathan-dsp/src/droid.rs, including the f32 input and final rounding.
static inline void leviathan_droid_sine(hv_bInf_t value, hv_bOutf_t output) {
    constexpr double pi = 3.14159265358979323846;
    constexpr double tau = 2.0 * pi;
    double x = value;
    x -= static_cast<int>(x / tau) * tau;
    if (x > pi) x -= tau;
    if (x < -pi) x += tau;
    if (x > pi / 2.0) x = pi - x;
    if (x < -pi / 2.0) x = -pi - x;
    const double xx = x * x;
    const double p = 1.0 + xx * (-1.0 / 6.0
        + xx * (1.0 / 120.0
        + xx * (-1.0 / 5040.0
        + xx * (1.0 / 362880.0
        + xx * (-1.0 / 39916800.0
        + xx * (1.0 / 6227020800.0
        + xx * (-1.0 / 1307674368000.0
        + xx * (1.0 / 355687428096000.0))))))));
    *output = static_cast<float>(x * p);
}
