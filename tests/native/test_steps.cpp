// dm_steps: a sequence of acquisitions with undo — a failure at any step releases exactly what was
// acquired, in reverse order, and the sequence can run again.
#include <string>
#include <vector>

#include "check.h"

extern "C" {
#include "dm_steps.h"
}

#define N 5

struct Fake {
    int fail_at = -1;      // step that fails (-1 = none)
    bool held[N] = {};     // what is currently acquired
    std::vector<int> log;  // undo order
};

static bool run_k(Fake *f, int k)
{
    if (k == f->fail_at) {
        return false;
    }
    f->held[k] = true;
    return true;
}
static void undo_k(Fake *f, int k)
{
    if (f->held[k]) {
        f->held[k] = false;
        f->log.push_back(k);
    }
}
template <int K> static bool run(void *c) { return run_k((Fake *)c, K); }
template <int K> static void undo(void *c) { undo_k((Fake *)c, K); }

static const dm_step_t steps[N] = {
    {"a", run<0>, undo<0>}, {"b", run<1>, undo<1>}, {"c", run<2>, undo<2>},
    {"d", run<3>, undo<3>}, {"e", run<4>, undo<4>},
};

int main()
{
    for (int k = 0; k < N; k++) {
        Fake f;
        f.fail_at = k;
        CHECK(dm_steps_run(steps, N, &f) == k, "failed step %d", k);
        // exactly steps 0..k-1 were acquired and are undone, in reverse order
        CHECK((int)f.log.size() == k, "undone %zu of %d", f.log.size(), k);
        for (int i = 0; i < k; i++) {
            CHECK(f.log[(size_t)i] == k - 1 - i, "undo order at %d: %d", i, f.log[(size_t)i]);
        }
        for (int i = 0; i < N; i++) {
            CHECK(!f.held[i], "step %d still held after failure at %d", i, k);
        }
        // a following run succeeds
        f.fail_at = -1;
        f.log.clear();
        CHECK(dm_steps_run(steps, N, &f) == -1, "second run");
        for (int i = 0; i < N; i++) {
            CHECK(f.held[i], "step %d held", i);
        }
        CHECK(f.log.empty(), "nothing undone on success");
        // a close undoes everything, in reverse
        dm_steps_undo(steps, N, &f);
        CHECK((int)f.log.size() == N && f.log[0] == N - 1 && f.log[N - 1] == 0, "close order");
        dm_steps_undo(steps, N, &f); // again: undo of a released step is harmless
        CHECK((int)f.log.size() == N, "second close does nothing");
    }
    // a step without undo is skipped
    static const dm_step_t one[] = {{"x", run<0>, nullptr}, {"y", run<1>, undo<1>}};
    Fake g;
    g.fail_at = 1;
    CHECK(dm_steps_run(one, 2, &g) == 1, "x ok, y fails");
    return check_summary();
}
