#include "OpenccJiebaHelper.hpp"

#include <cassert>
#include <type_traits>

using Helper = OpenccJiebaHelper;
using Mode = Helper::TokenizeMode;

static_assert(std::is_same_v<decltype(&opencc_jieba_tokenize),
    bool (*)(const void *, const char *, size_t, uint32_t, bool, OpenccJiebaTokenBuffer *)>);
static_assert(std::is_same_v<decltype(&opencc_jieba_token_buffer_free),
    void (*)(OpenccJiebaTokenBuffer *)>);

static std::string_view text(std::string_view input, Helper::Token token) {
    return input.substr(token.byte_start, token.byte_end - token.byte_start);
}

static void compare_segmentation(const Helper &helper, std::string_view input, Mode mode, bool hmm) {
    const auto tokens = helper.tokenize(input, mode, hmm);
    const auto legacy = mode == Mode::Default ? helper.cut(input, hmm) : helper.cutForSearch(input, hmm);
    assert(tokens.size() == legacy.size());
    std::vector<std::size_t> scalars(input.size() + 1);
    for (std::size_t i = 0; i < input.size(); ++i) {
        scalars[i + 1] = scalars[i] + ((static_cast<unsigned char>(input[i]) & 0xc0) != 0x80);
    }
    bool overlaps = false;
    for (std::size_t i = 0; i < tokens.size(); ++i) {
        const auto &token = tokens[i];
        assert(token.byte_start < token.byte_end && token.byte_end <= input.size());
        assert(token.start == scalars[token.byte_start]);
        assert(token.end == scalars[token.byte_end]);
        assert(text(input, token) == legacy[i]);
        if (i && token.start < tokens[i - 1].end) overlaps = true;
    }
    assert(overlaps == (mode == Mode::Search));
}

int main() {
    Helper helper;
    assert(helper.addWord(u8"甲-乙", 100000, "nz"));
    const std::string_view sample = u8"南京市长江大桥與軟體，甲-乙 WES-5.4.5 C++ C# foo_bar api-v2 Rust-1.75.0\r\n𠀀🙂\t!";
    for (std::size_t size : {16383, 16384, 16385}) {
        std::string input;
        while (input.size() + sample.size() <= size) input.append(sample);
        input.resize(size, 'x');
        for (Mode mode : {Mode::Default, Mode::Search}) {
            for (bool hmm : {false, true}) {
                compare_segmentation(helper, input, mode, hmm);
            }
        }
    }
    const auto compound = helper.tokenize(u8"甲-乙", Mode::Default, false);
    assert(compound.size() == 1 && text(u8"甲-乙", compound.front()) == u8"甲-乙");

    constexpr char embedded[] = u8"𠀀\0\r\n";
    const std::string_view input(embedded, sizeof(embedded) - 1);
    std::vector<Helper::Token> retained;
    {
        Helper temporary;
        std::string owned(input);
        retained = temporary.tokenize(owned);
    }
    assert(retained.size() == 3);
    assert(text(input, retained[0]) == u8"𠀀" && retained[0].start == 0 && retained[0].end == 1);
    assert(text(input, retained[1]) == std::string_view("\0", 1));
    assert(text(input, retained[2]) == "\r\n" && retained[2].start == 2 && retained[2].end == 4);
    const char unterminated[] = {'a', 'b', 'c'};
    assert(helper.tokenize(std::string_view(unterminated, 3)).size() == 1);

    for (auto mode : {Mode::Default, static_cast<Mode>(2)}) {
        bool threw = false;
        try {
            (void) helper.tokenize(mode == Mode::Default ? std::string_view("\xff", 1) : std::string_view{}, mode);
        } catch (const std::runtime_error &error) {
            threw = true;
            assert(std::string_view(error.what()) == (mode == Mode::Default ? "Invalid UTF-8 input" : "Invalid tokenize mode: 2"));
            assert(Helper::lastError() == error.what());
        }
        assert(threw);
        assert(helper.tokenize(std::string_view{}).empty());
        assert(Helper::lastError() == "No error");
    }
}
