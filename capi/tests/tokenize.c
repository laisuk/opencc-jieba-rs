#include "opencc_jieba_capi.h"

#include <assert.h>
#include <string.h>

static void expect_empty(const OpenccJiebaTokenBuffer *buffer) {
    assert(buffer->data == NULL && buffer->len == 0 && buffer->capacity == 0);
}

static void expect_error(const char *expected) {
    char *error = opencc_jieba_last_error();
    assert(error && strcmp(error, expected) == 0);
    opencc_jieba_free_string(error);
}

static bool is_continuation(char value) {
    return ((unsigned char)value & 0xc0) == 0x80;
}

static void compare_segmentation(const void *instance, const char *input, uint32_t mode, bool hmm) {
    const size_t len = strlen(input);
    size_t *scalars = malloc((len + 1) * sizeof(*scalars));
    assert(scalars);
    scalars[0] = 0;
    for (size_t i = 0; i < len; ++i) {
        scalars[i + 1] = scalars[i] + !is_continuation(input[i]);
    }
    OpenccJiebaTokenBuffer output = {0};
    assert(opencc_jieba_tokenize(instance, input, len, mode, hmm, &output));
    assert(output.data && output.capacity >= output.len);
    char **legacy = mode == OPENCC_JIEBA_TOKENIZE_SEARCH
                        ? opencc_jieba_cut_for_search(instance, input, hmm)
                        : opencc_jieba_cut(instance, input, hmm);
    assert(legacy);
    bool overlaps = false;
    for (size_t i = 0; i < output.len; ++i) {
        const OpenccJiebaToken token = output.data[i];
        assert(token.byte_start < token.byte_end && token.byte_end <= len);
        assert(!is_continuation(input[token.byte_start]));
        assert(token.byte_end == len || !is_continuation(input[token.byte_end]));
        assert(token.start == scalars[token.byte_start]);
        assert(token.end == scalars[token.byte_end]);
        assert(legacy[i] && strlen(legacy[i]) == token.byte_end - token.byte_start);
        assert(memcmp(legacy[i], input + token.byte_start, strlen(legacy[i])) == 0);
        if (i && token.start < output.data[i - 1].end) overlaps = true;
    }
    assert(legacy[output.len] == NULL);
    assert(overlaps == (mode == OPENCC_JIEBA_TOKENIZE_SEARCH));
    opencc_jieba_free_string_array(legacy);
    opencc_jieba_token_buffer_free(&output);
    expect_empty(&output);
    free(scalars);
}

int main(void) {
    void *instance = opencc_jieba_new();
    assert(instance);
    assert(opencc_jieba_add_word(instance, u8"甲-乙", true, 100000, "nz"));
    const char sample[] = u8"南京市长江大桥與軟體，甲-乙 WES-5.4.5 C++ C# foo_bar api-v2 Rust-1.75.0\r\n𠀀🙂\t!";
    const size_t sample_len = sizeof(sample) - 1;
    char large[16386];
    for (size_t size = 16383; size <= 16385; ++size) {
        const size_t copies = size / sample_len;
        for (size_t i = 0; i < copies; ++i) {
            memcpy(large + i * sample_len, sample, sample_len);
        }
        memset(large + copies * sample_len, 'x', size - copies * sample_len);
        large[size] = '\0';
        for (uint32_t mode = OPENCC_JIEBA_TOKENIZE_DEFAULT; mode <= OPENCC_JIEBA_TOKENIZE_SEARCH; ++mode) {
            compare_segmentation(instance, sample, mode, false);
            compare_segmentation(instance, sample, mode, true);
            compare_segmentation(instance, large, mode, false);
            compare_segmentation(instance, large, mode, true);
        }
    }

    OpenccJiebaTokenBuffer output;
    assert(!opencc_jieba_tokenize(instance, "\xff", 1, 0, true, &output));
    expect_empty(&output);
    expect_error("Invalid UTF-8 input");
    assert(!opencc_jieba_tokenize(NULL, NULL, 0, 0, true, &output));
    expect_empty(&output);
    assert(!opencc_jieba_tokenize(instance, NULL, 1, 0, true, &output));
    expect_empty(&output);
    assert(!opencc_jieba_tokenize(instance, sample, SIZE_MAX, 0, true, &output));
    expect_empty(&output);
    assert(!opencc_jieba_tokenize(instance, NULL, 0, 2, true, &output));
    expect_empty(&output);
    expect_error("Invalid tokenize mode: 2");
    assert(!opencc_jieba_tokenize(instance, sample, sample_len, 0, true, NULL));
    expect_error("Invalid output buffer");
    assert(opencc_jieba_tokenize(instance, NULL, 0, 0, true, &output));
    expect_empty(&output);
    expect_error("No error");
    assert(opencc_jieba_tokenize(instance, "", 0, 1, false, &output));
    expect_empty(&output);

    const char input[] = u8"𠀀\0\r\n";
    assert(opencc_jieba_tokenize(instance, input, sizeof(input) - 1, 0, true, &output));
    opencc_jieba_delete(instance);
    assert(output.data && output.len == 3 && output.capacity >= output.len);
    const OpenccJiebaToken expected[] = {{0, 1, 0, 4}, {1, 2, 4, 5}, {2, 4, 5, 7}};
    for (size_t i = 0; i < output.len; ++i) {
        assert(output.data[i].start == expected[i].start && output.data[i].end == expected[i].end);
        assert(output.data[i].byte_start == expected[i].byte_start && output.data[i].byte_end == expected[i].byte_end);
    }
    OpenccJiebaTokenBuffer failed;
    assert(!opencc_jieba_tokenize(NULL, NULL, 0, 0, true, &failed));
    opencc_jieba_token_buffer_free(&output);
    opencc_jieba_token_buffer_free(&output);
    opencc_jieba_token_buffer_free(NULL);
    expect_empty(&output);
    expect_error("Invalid argument: instance/input is NULL");
    return 0;
}
