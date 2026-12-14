// A minimal JSON reader for the shared test vectors (tests/vectors/*/vectors.json) — enough for
// our own generated files: objects, arrays, strings without escapes, numbers, booleans.
#pragma once
#include <cctype>
#include <cstdint>
#include <cstdlib>
#include <map>
#include <string>
#include <vector>

struct J {
    enum { NUL, NUM, STR, ARR, OBJ, BOOL } t = NUL;
    double n = 0;
    std::string s;
    std::vector<J> a;
    std::map<std::string, J> o;
    const J &operator[](const char *k) const { return o.at(k); }
    bool has(const char *k) const { return o.count(k) != 0; }
    uint32_t u() const { return (uint32_t)n; }
};

struct Parser {
    const std::string &s;
    size_t i = 0;
    void ws() { while (i < s.size() && isspace((unsigned char)s[i])) i++; }
    J parse()
    {
        ws();
        J j;
        char c = s[i];
        if (c == '{') {
            j.t = J::OBJ;
            i++;
            for (ws(); s[i] != '}'; ws()) {
                std::string k = parse().s;
                ws();
                i++; // ':'
                j.o[k] = parse();
                ws();
                if (s[i] == ',') i++;
            }
            i++;
        } else if (c == '[') {
            j.t = J::ARR;
            i++;
            for (ws(); s[i] != ']'; ws()) {
                j.a.push_back(parse());
                ws();
                if (s[i] == ',') i++;
            }
            i++;
        } else if (c == '"') {
            j.t = J::STR;
            for (i++; s[i] != '"'; i++) j.s += s[i];
            i++;
        } else if (s.compare(i, 4, "true") == 0 || s.compare(i, 5, "false") == 0) {
            j.t = J::BOOL;
            j.n = s[i] == 't';
            i += j.n ? 4 : 5;
        } else {
            j.t = J::NUM;
            char *e;
            j.n = strtod(s.c_str() + i, &e);
            i = (size_t)(e - s.c_str());
        }
        return j;
    }
};
