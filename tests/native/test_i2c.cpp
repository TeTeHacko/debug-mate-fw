// Host tests: bit-banged I2C master against a simulated device (dm_swi2c) and the sensor
// conversions / address hints (dm_i2cdev).
#include <cmath>
#include <cstring>
#include <string>
#include <vector>

#include "check.h"
#include "dm_i2cdev.h"
#include "dm_swi2c.h"

// ── a simulated I2C device on open-drain lines ────────────────────────────────

struct Sim {
    bool mscl = true, msda = true; // master releases the line
    bool ssda = true;              // device releases SDA
    bool hold_scl = false;         // device holds SCL low forever (stuck)
    int stretch = 0;               // get_scl() polls the device still holds SCL after a release
    int stretch_each = 0;          // stretch armed at every 9th clock (after ACK)
    uint8_t addr = 0x44;
    bool present = true;
    enum { IDLE, ADDR, WRITE, READ } st = IDLE;
    int bit = 0, rbit = 0;
    uint8_t sh = 0, cur = 0;
    bool ack_phase = false, just_addressed = false, m_ack = false;
    std::vector<uint8_t> written, to_read;
    size_t rd = 0;
    int starts = 0, stops = 0;

    bool scl() const { return mscl && !hold_scl && stretch == 0; }
    bool sda() const { return msda && ssda; }

    void drive_bit() { ssda = (cur >> (7 - rbit)) & 1; }

    void change(bool new_mscl, bool new_msda)
    {
        bool os = scl(), od = sda();
        mscl = new_mscl;
        msda = new_msda;
        bool ns = scl(), nd = sda();
        if (os && ns && od && !nd) { // START
            st = ADDR, bit = 0, sh = 0, ack_phase = false, ssda = true, starts++;
            return;
        }
        if (os && ns && !od && nd) { // STOP
            st = IDLE, ssda = true, stops++;
            return;
        }
        if (!os && ns) { // rising
            if (ack_phase) {
                if (st == READ) m_ack = !sda();
            } else if (st == ADDR || st == WRITE) {
                sh = (uint8_t)(sh << 1 | sda());
                bit++;
            }
            return;
        }
        if (os && !ns) { // falling
            if (ack_phase) {
                ack_phase = false;
                ssda = true;
                if (stretch_each) stretch = stretch_each;
                if (st == READ) {
                    if (just_addressed || m_ack) {
                        cur = rd < to_read.size() ? to_read[rd++] : 0xFF;
                        rbit = 0;
                        drive_bit();
                        rbit = 1;
                    } else {
                        st = IDLE;
                    }
                    just_addressed = false;
                }
                return;
            }
            if (st == READ) {
                if (rbit < 8) {
                    drive_bit();
                    rbit++;
                } else {
                    ssda = true; // the master's ACK / NACK
                    ack_phase = true;
                }
                return;
            }
            if ((st == ADDR || st == WRITE) && bit == 8) {
                if (st == ADDR) {
                    if ((sh >> 1) == addr && present) {
                        st = (sh & 1) ? READ : WRITE;
                        just_addressed = st == READ;
                        ssda = false;
                    } else {
                        st = IDLE;
                        bit = 0;
                        return;
                    }
                } else {
                    written.push_back(sh);
                    ssda = false;
                }
                ack_phase = true;
                bit = 0;
                sh = 0;
            }
        }
    }
};

static Sim sim;
static void s_scl(void *, bool h) { sim.change(h, sim.msda); }
static void s_sda(void *, bool h) { sim.change(sim.mscl, h); }
static bool g_scl(void *)
{
    if (sim.mscl && sim.stretch > 0) {
        if (--sim.stretch == 0) {
            sim.stretch = 0;
        }
        return false;
    }
    return sim.scl();
}
static bool g_sda(void *) { return sim.sda(); }
static void s_half(void *) {}
static const dm_swi2c_t bus = {s_scl, s_sda, g_scl, g_sda, s_half, nullptr};

static void test_bus()
{
    sim = Sim();
    CHECK(dm_swi2c_xfer(&bus, 0x44, nullptr, 0, nullptr, 0) == DM_I2C_OK, "probe present");
    CHECK(dm_swi2c_xfer(&bus, 0x45, nullptr, 0, nullptr, 0) == DM_I2C_NACK_ADDR, "probe absent");
    CHECK(sim.starts == 2 && sim.stops == 2 && sim.sda() && sim.scl(), "start/stop, bus idle after");

    // write 2 bytes, repeated START, read 6
    sim = Sim();
    sim.to_read = {0x66, 0x66, 0x93, 0x80, 0x00, 0xA2};
    uint8_t w[2] = {0x24, 0x00}, r[6] = {};
    CHECK(dm_swi2c_xfer(&bus, 0x44, w, 2, r, 6) == DM_I2C_OK, "write + read");
    CHECK(sim.written == std::vector<uint8_t>({0x24, 0x00}), "written %zu", sim.written.size());
    CHECK(std::memcmp(r, sim.to_read.data(), 6) == 0, "read %02x %02x .. %02x", r[0], r[1], r[5]);
    CHECK(sim.starts == 2 && sim.rd == 6, "repeated start, 6 bytes");

    // direct read (no write phase) with clock stretching after every byte
    sim = Sim();
    sim.to_read = {0x1C, 0x80};
    sim.stretch_each = 50;
    uint8_t r2[2] = {};
    CHECK(dm_swi2c_xfer(&bus, 0x44, nullptr, 0, r2, 2) == DM_I2C_OK && r2[0] == 0x1C && r2[1] == 0x80,
          "read with stretching: %02x %02x", r2[0], r2[1]);
    CHECK(sim.written.empty() && sim.starts == 1, "no write phase");

    // stretching beyond the limit
    sim = Sim();
    sim.stretch_each = DM_SWI2C_STRETCH_MAX + 10;
    uint8_t one = 1;
    CHECK(dm_swi2c_xfer(&bus, 0x44, &one, 1, nullptr, 0) == DM_I2C_STRETCH, "stretch timeout");

    // stuck SDA: a device mid-read holding a 0 → recovery clocks it out
    sim = Sim();
    sim.st = Sim::READ, sim.cur = 0x00, sim.rbit = 3, sim.ssda = false;
    CHECK(dm_swi2c_xfer(&bus, 0x44, nullptr, 0, nullptr, 0) == DM_I2C_BUS_STUCK, "xfer refuses a stuck bus");
    bool sda_low = false, scl_low = true;
    CHECK(dm_swi2c_recover(&bus, &sda_low, &scl_low) == DM_I2C_OK && sda_low && !scl_low, "recovered");
    CHECK(sim.sda() && sim.scl() && sim.st == Sim::IDLE, "idle after recovery");
    CHECK(dm_swi2c_xfer(&bus, 0x44, nullptr, 0, nullptr, 0) == DM_I2C_OK, "usable again");

    // SCL held low: nothing to do
    sim = Sim();
    sim.hold_scl = true;
    CHECK(dm_swi2c_recover(&bus, &sda_low, &scl_low) == DM_I2C_BUS_STUCK && scl_low, "SCL stuck");
}

// ── sensors ──────────────────────────────────────────────────────────────────

static bool near(double a, double b, double eps) { return std::fabs(a - b) < eps; }

static void test_sensors()
{
    const uint8_t beef[2] = {0xBE, 0xEF};
    CHECK(dm_crc8_sensirion(beef, 2) == 0x92, "Sensirion datasheet CRC example");

    double t, h, p;
    const uint8_t sht[6] = {0x66, 0x66, 0x93, 0x80, 0x00, 0xA2};
    CHECK(dm_sht4x_decode(sht, &t, &h) && near(t, 25.0, 1e-9) && near(h, 56.50095, 1e-4), "SHT4x %.4f %.4f", t, h);
    CHECK(dm_sht3x_decode(sht, &t, &h) && near(t, 25.0, 1e-9) && near(h, 50.00076, 1e-4), "SHT3x %.4f %.4f", t, h);
    uint8_t bad[6];
    std::memcpy(bad, sht, 6);
    bad[5] ^= 1;
    CHECK(!dm_sht4x_decode(bad, &t, &h), "CRC error rejected");

    const uint8_t aht[7] = {0x1C, 0x80, 0x00, 0x06, 0x00, 0x00, 0x4E};
    CHECK(dm_aht20_decode(aht, &t, &h) && near(t, 25.0, 1e-9) && near(h, 50.0, 1e-9), "AHT20 %.3f %.3f", t, h);
    uint8_t busy[7];
    std::memcpy(busy, aht, 7);
    busy[0] |= 0x80;
    CHECK(!dm_aht20_decode(busy, &t, &h), "busy rejected");

    // BMP280 datasheet §8.1 example
    static const int dig[12] = {27504, 26435, -1000, 36477, -10685, 3024, 2855, 140, -7, 15500, -14600, 6000};
    uint8_t nvm[24];
    for (size_t i = 0; i < 12; i++) {
        nvm[2 * i] = (uint8_t)(dig[i] & 0xFF);
        nvm[2 * i + 1] = (uint8_t)((dig[i] >> 8) & 0xFF);
    }
    dm_bmp280_calib_t c2;
    dm_bmp280_calib(nvm, &c2);
    CHECK(c2.t1 == 27504 && c2.t3 == -1000 && c2.p1 == 36477 && c2.p8 == -14600, "BMP280 calibration");
    CHECK(dm_bmp280_compensate(&c2, 519888, 415148, &t, &p) && near(t, 25.08, 0.01) && near(p, 100653.27, 0.1),
          "BMP280 %.2f C %.2f Pa", t, p);
    // the same raw values as data registers (press msb lsb xlsb, temp msb lsb xlsb)
    const uint8_t d280[6] = {415148 >> 12, (415148 >> 4) & 0xFF, (415148 & 0xF) << 4,
                             519888 >> 12, (519888 >> 4) & 0xFF, (519888 & 0xF) << 4};
    CHECK(dm_bmp280_decode(&c2, d280, &t, &p) && near(t, 25.08, 0.01), "BMP280 data bytes");
    CHECK(!dm_bmp280_compensate(&c2, 0x80000, 415148, &t, &p), "skipped measurement rejected");

    // BMP388: an NVM image and raw values cross-checked with an independent implementation of the
    // datasheet formulas (§9.1-9.3): T = 24.9514 °C, p = 98486.64 Pa.
    const uint8_t nvm3[21] = {0xCC, 0x6A, 0x25, 0x4B, 0xF9, 0x3B, 0xF7, 0x1A, 0xF4, 0x23, 0x00,
                              0x4D, 0x62, 0x58, 0x76, 0x03, 0xF9, 0x9F, 0x42, 0x09, 0xC4};
    dm_bmp3_calib_t c3;
    dm_bmp3_calib(nvm3, &c3);
    const uint8_t d3[6] = {0x10, 0x5E, 0x5F, 0xC8, 0x16, 0x80};
    dm_bmp3_compensate(&c3, d3, &t, &p);
    CHECK(near(t, 24.951356948901093, 1e-9) && near(p, 98486.64457506027, 1e-6), "BMP388 %.6f C %.4f Pa", t, p);

    CHECK(near(dm_max17048_volts(0xC350), 3.90625, 1e-9) && near(dm_max17048_soc(0x5780), 87.5, 1e-9),
          "MAX17048");

    CHECK(std::string(dm_i2c_hint(0x44)) == "SHT3x / SHT4x" && std::string(dm_i2c_hint(0x3C)).find("OLED") == 0 &&
              std::string(dm_i2c_hint(0x01)).empty(),
          "hints");
}

static uint8_t bmp_id_d0, bmp_id_00, bmp_first_cal_byte;

static bool bmp_read(uint8_t, uint8_t reg, uint8_t *out, size_t n)
{
    memset(out, 0, n);
    *out = reg == 0xD0 ? bmp_id_d0 : reg == 0x00 ? bmp_id_00 : bmp_first_cal_byte;
    return true;
}

static void test_bmp_identify()
{
    uint8_t nvm[24];
    bool has_cal;
    bmp_id_d0 = 0;
    bmp_id_00 = 0x60;
    bmp_first_cal_byte = 0x50;
    CHECK(dm_bmp_identify(bmp_read, 0x77, nvm, &has_cal) == DM_BMP390 && has_cal && nvm[0] == 0x50,
          "BMP390 identification survives calibration read");
    bmp_id_00 = 0x50;
    bmp_first_cal_byte = 0x60;
    CHECK(dm_bmp_identify(bmp_read, 0x77, nvm, &has_cal) == DM_BMP388 && has_cal,
          "BMP388 identification survives calibration read");
    bmp_id_d0 = 0x58;
    CHECK(dm_bmp_identify(bmp_read, 0x77, nvm, &has_cal) == DM_BMP280 && has_cal,
          "BMP280 identified by its own ID register");
}

int main()
{
    test_bmp_identify();
    test_bus();
    test_sensors();
    return check_summary();
}
