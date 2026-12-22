#include "opencc_jieba_capi.h"

#include <assert.h>
#include <string.h>

static void expect_empty(const opencc_jieba_utf8_buffer_t *buffer) {
    assert(buffer->data == NULL && buffer->len == 0 && buffer->capacity == 0);
}

static void expect_error(const char *expected) {
    char *error = opencc_jieba_last_error();
    assert(error && strcmp(error, expected) == 0);
    opencc_jieba_free_string(error);
}

int main(void) {
    const char input[] = "\xe6\xb1\x89\0\xf0\xa0\x80\x80\xe5\xad\x97";
    const char expected[] = "\xe6\xbc\xa2\0\xf0\xa0\x80\x80\xe5\xad\x97";
    void *instance = opencc_jieba_new();
    assert(instance);
    opencc_jieba_utf8_buffer_t output;

    assert(!opencc_jieba_convert_utf8(instance, "\xff", 1, "s2t", false, &output));
    expect_empty(&output);
    expect_error("Invalid UTF-8 input");
    assert(!opencc_jieba_convert_utf8(NULL, input, 3, "s2t", false, &output));
    expect_empty(&output);
    assert(!opencc_jieba_convert_utf8(instance, NULL, 1, "s2t", false, &output));
    expect_empty(&output);
    assert(!opencc_jieba_convert_utf8(instance, input, 3, NULL, false, &output));
    expect_empty(&output);
    assert(!opencc_jieba_convert_utf8(instance, input, 3, "s2t", false, NULL));
    expect_error("Invalid output buffer");
    assert(!opencc_jieba_convert_utf8(instance, NULL, 0, "unknown", false, &output));
    expect_empty(&output);
    opencc_jieba_utf8_buffer_free(&output);
    expect_error("Invalid config: unknown");

    assert(opencc_jieba_convert_utf8(instance, NULL, 0, "s2t", false, &output));
    expect_empty(&output);
    expect_error("No error");
    assert(opencc_jieba_convert_utf8(instance, input, sizeof(input) - 1, "S2T", false, &output));
    opencc_jieba_delete(instance);
    assert(output.data && output.len == sizeof(expected) - 1 && output.capacity >= output.len);
    assert(memcmp(output.data, expected, output.len) == 0);
    opencc_jieba_utf8_buffer_free(&output);
    expect_empty(&output);
    opencc_jieba_utf8_buffer_free(&output);
    opencc_jieba_utf8_buffer_free(NULL);
    expect_empty(&output);
}
