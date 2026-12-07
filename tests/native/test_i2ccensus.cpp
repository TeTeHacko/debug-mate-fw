// Host tests: who answers on a sniffed bus, and who stopped (dm_i2ccensus).
#include "check.h"
#include "dm_i2ccensus.h"

int main()
{
    dm_i2ccensus_t c;
    dm_i2ccensus_init(&c);
    uint8_t a = 0;
    CHECK(dm_i2ccensus_feed(&c, "0x40 R 41", &a) == DM_CENSUS_NONE && a == 0x40, "one answer is not enough");
    CHECK(dm_i2ccensus_feed(&c, "0x40 R 41", &a) == DM_CENSUS_NEW, "new after the second");
    CHECK(dm_i2ccensus_feed(&c, "0x4D R", &a) == DM_CENSUS_NONE && dm_i2ccensus_feed(&c, "0x4D R", &a) == DM_CENSUS_NONE,
          "an ACKed read with no data is a glitch");
    CHECK(dm_i2ccensus_feed(&c, "0x40 W 00 | R 41 27", &a) == DM_CENSUS_NONE, "known");
    dm_i2ccensus_feed(&c, "0x40 R 41", &a); // a real device: answers again and again
    CHECK(dm_i2ccensus_feed(&c, "0x38 R NACK", &a) == DM_CENSUS_NONE && !dm_i2ccensus_present(&c, 0x38),
          "never answered: no news");
    // INA226 rewired wrongly: NACKs; lost after DM_CENSUS_LOST_AFTER in a row
    dm_census_ev_t ev = DM_CENSUS_NONE;
    for (int i = 0; i < DM_CENSUS_LOST_AFTER; i++) ev = dm_i2ccensus_feed(&c, "0x40 R NACK", &a);
    CHECK(ev == DM_CENSUS_LOST && dm_i2ccensus_lost(&c, 0x40) && !dm_i2ccensus_present(&c, 0x40), "lost");
    CHECK(dm_i2ccensus_feed(&c, "0x40 R NACK", &a) == DM_CENSUS_NONE, "reported once");
    // one answer in between resets the count
    dm_i2ccensus_feed(&c, "0x77 R 00", &a);
    dm_i2ccensus_feed(&c, "0x77 R 00", &a);
    dm_i2ccensus_feed(&c, "0x77 R NACK", &a);
    dm_i2ccensus_feed(&c, "0x77 R 00", &a);
    dm_i2ccensus_feed(&c, "0x77 R NACK", &a);
    CHECK(dm_i2ccensus_feed(&c, "0x77 R NACK", &a) == DM_CENSUS_NONE, "misses reset by an answer");
    CHECK(dm_i2ccensus_feed(&c, "0x40 R 41", &a) == DM_CENSUS_BACK && dm_i2ccensus_present(&c, 0x40), "back");
    CHECK(dm_i2ccensus_feed(&c, "(i2c bus released)", &a) == DM_CENSUS_NONE, "other lines ignored");
    // a master rebooting with its pins changing hands: noise answered at 0x46 twice and at 0x7F
    CHECK(dm_i2ccensus_feed(&c, "0x7F R 00", &a) == DM_CENSUS_NONE && dm_i2ccensus_feed(&c, "0x7F R 00", &a) == DM_CENSUS_NONE &&
              !dm_i2ccensus_present(&c, 0x7F),
          "reserved addresses are never counted");
    dm_i2ccensus_feed(&c, "0x46 W", &a);
    CHECK(dm_i2ccensus_feed(&c, "0x46 W", &a) == DM_CENSUS_NEW, "two answers: counted");
    for (int i = 0; i < DM_CENSUS_LOST_AFTER; i++) ev = dm_i2ccensus_feed(&c, "0x46 W NACK", &a);
    CHECK(ev == DM_CENSUS_NONE && !dm_i2ccensus_lost(&c, 0x46) && !dm_i2ccensus_present(&c, 0x46),
          "a few answers then silence: noise, forgotten, not lost");
    dm_i2ccensus_feed(&c, "0x46 W", &a);
    CHECK(dm_i2ccensus_feed(&c, "0x46 W", &a) == DM_CENSUS_NEW, "and counted again when it really answers");
    return check_summary();
}
