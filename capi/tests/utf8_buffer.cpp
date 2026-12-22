#include "OpenccJiebaHelper.hpp"

#include <cassert>

int main() {
    OpenccJiebaHelper converter;
    constexpr char input[] = u8"汉\0𠀀字";
    constexpr char expected[] = u8"漢\0𠀀字";
    constexpr char unterminated[] = {'\xe6', '\xb1', '\x89'};
    const std::string_view view(input, sizeof(input) - 1);
    const std::string_view converted(expected, sizeof(expected) - 1);

    assert(converter.convert(view) == converted);
    assert(converter.convert(view, "S2T", false) == converted);
    assert(converter.convert(std::string_view(unterminated, 3)) == u8"漢");
    assert(converter.convert_cstr(input) == u8"漢");
    assert(converter.convert(view, "unknown", false) == "Invalid config: unknown");
    assert(converter.convert_cstr(input, "unknown", false) == "Invalid config: unknown");
    assert(converter.convert("\xff") == "Invalid UTF-8 input");
    assert(converter.convert(std::string_view{}, "unknown") == "Invalid config: unknown");
    assert(converter.convert(std::string_view{}).empty());
    assert(OpenccJiebaHelper::lastError() == "No error");

    // Exercise the helper's ownership path repeatedly with embedded NULs.
    for (int i = 0; i < 10; ++i) {
        assert(converter.convert(view) == converted);
    }
    opencc_jieba_utf8_buffer_t empty{};
    opencc_jieba_utf8_buffer_free(&empty);
    opencc_jieba_utf8_buffer_free(&empty);
    opencc_jieba_utf8_buffer_free(nullptr);
    assert(!opencc_jieba_convert_utf8(nullptr, nullptr, 0, "s2t", false, &empty));
    assert(empty.data == nullptr && empty.len == 0 && empty.capacity == 0);
}
