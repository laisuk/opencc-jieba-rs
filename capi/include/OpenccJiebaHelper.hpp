#pragma once

#include "opencc_jieba_capi.h"

#include <memory>
#include <stdexcept>
#include <optional>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

// RAII convenience wrapper around the opencc-jieba C API.
//
// This helper owns exactly one native OpenCC-Jieba instance and releases it
// with `opencc_jieba_delete()` in the destructor.
//
// It preserves the native API's behavior where practical:
// - Conversion config names are passed through unchanged.
// - When conversion reports a native failure, the helper returns `lastError()`.
// - Returned native strings and arrays are copied into standard C++ types and
//   released immediately with the matching C API free function.
// - Custom Jieba user dictionaries and custom OpenCC conversion dictionaries
//   are copied by the native constructors, so caller-owned input storage only
//   needs to remain valid for the duration of construction.
class OpenccJiebaHelper {
public:
    /**
     * One owned Jieba user-dictionary entry used during construction.
     *
     * `word` and `tag`, when present, must be valid UTF-8 and must not contain
     * embedded NUL bytes.
     *
     * An empty `tag` is passed as NULL to the native API.
     */
    struct UserDictEntry {
        /** Word or phrase to add to the Jieba segmentation dictionary. */
        std::string word;

        /** Jieba frequency value. */
        std::size_t freq;

        /** Optional Jieba part-of-speech tag. Empty means no tag. */
        std::string tag;
    };

    /**
     * One owned UTF-8 source-target conversion mapping.
     */
    struct CustomPair {
        /** Source dictionary key. */
        std::string source;

        /** Replacement dictionary value. */
        std::string target;
    };

    /**
     * One owned custom OpenCC conversion-dictionary specification.
     *
     * `slot` must be one of the `OPENCC_JIEBA_DICT_SLOT_*` constants and
     * `mode` must be `OPENCC_JIEBA_CUSTOM_DICT_APPEND` or
     * `OPENCC_JIEBA_CUSTOM_DICT_OVERRIDE`.
     */
    struct CustomDictSpec {
        opencc_jieba_dict_slot_t slot;
        opencc_jieba_custom_dict_mode_t mode;
        std::vector<CustomPair> pairs;
    };

    /**
     * One Jieba tagged token.
     */
    struct Tag {
        std::string word;
        std::string tag;
    };

    enum class TokenizeMode : uint32_t {
        Default = OPENCC_JIEBA_TOKENIZE_DEFAULT,
        Search = OPENCC_JIEBA_TOKENIZE_SEARCH
    };

    // Owning offset value; no view or pointer into the original input.
    using Token = OpenccJiebaToken;

    /**
     * One keyword and its weight.
     */
    struct WeightedKeyword {
        std::string keyword;
        double weight;
    };

    // Creates a new native OpenCC-Jieba instance with the built-in Jieba and
    // OpenCC dictionaries.
    //
    // Throws std::runtime_error if native construction fails.
    OpenccJiebaHelper()
        : instance_(createDefault()) {
    }

    /**
     * Creates an OpenCC-Jieba instance with custom Jieba user-dictionary
     * entries and the built-in OpenCC conversion dictionaries.
     */
    explicit OpenccJiebaHelper(const std::vector<UserDictEntry> &entries)
        : instance_(createWithUserDict(entries)) {
    }

    /**
     * Creates an OpenCC-Jieba instance with the built-in Jieba dictionary and
     * custom OpenCC conversion dictionaries.
     */
    explicit OpenccJiebaHelper(const std::vector<CustomDictSpec> &specs)
        : instance_(createWithCustomDicts(specs)) {
    }

    /**
     * Creates an OpenCC-Jieba instance with both custom Jieba segmentation
     * entries and custom OpenCC conversion dictionaries.
     *
     * This is the recommended constructor when custom phrase mappings depend
     * on Jieba preserving the source phrase as a single token.
     */
    OpenccJiebaHelper(
        const std::vector<UserDictEntry> &entries,
        const std::vector<CustomDictSpec> &specs
    )
        : instance_(createWithUserDictAndCustom(entries, specs)) {
    }

    OpenccJiebaHelper(const OpenccJiebaHelper &) = delete;

    OpenccJiebaHelper &operator=(const OpenccJiebaHelper &) = delete;

    OpenccJiebaHelper(OpenccJiebaHelper &&other) noexcept
        : instance_(std::exchange(other.instance_, nullptr)),
          config_(std::move(other.config_)),
          punctuationEnabled_(other.punctuationEnabled_) {
    }

    OpenccJiebaHelper &operator=(OpenccJiebaHelper &&other) noexcept {
        if (this != &other) {
            cleanup();
            instance_ = std::exchange(other.instance_, nullptr);
            config_ = std::move(other.config_);
            punctuationEnabled_ = other.punctuationEnabled_;
        }
        return *this;
    }

    ~OpenccJiebaHelper() noexcept { cleanup(); }

    /**
     * Adds or updates a word using the managed native instance (C++17).
     * Omitted frequency is automatic; an explicit zero remains zero.
     * Omitted tag is NULL; an explicitly empty tag remains present.
     * Inputs must be UTF-8 without embedded NUL bytes.
     * Returns false on native failure; inspect lastError() on the same thread.
     * Callers must synchronize access: mutation must not race with conversion,
     * segmentation, or any other access to this instance.
     *
     * @since C API v0.8.1.1.
     */
    [[nodiscard]] bool addWord(
        const std::string_view word,
        const std::optional<std::size_t> freq = std::nullopt,
        const std::optional<std::string_view> &tag = std::nullopt
    ) const {
        return registerJiebaWord(opencc_jieba_add_word, word, freq, tag);
    }

    /**
     * Registers the word and its Simplified/Traditional counterpart when distinct.
     * Accepts the same arguments and follows the same error and synchronization
     * contract as addWord().
     *
     * @since Project v0.9.1 (C API v0.9.1.0).
     */
    [[nodiscard]] bool addWordExtended(
        const std::string_view word,
        const std::optional<std::size_t> freq = std::nullopt,
        const std::optional<std::string_view> &tag = std::nullopt
    ) const {
        return registerJiebaWord(opencc_jieba_add_word_extended, word, freq, tag);
    }

    // ---------------------------
    // Stateful conversion config
    // ---------------------------

    // Stores the exact config name for stateful convert() calls.
    //
    // Invalid names are intentionally preserved so the native C API can
    // surface its own "Invalid config: ..." behavior rather than silently
    // falling back to another config.
    void setConfig(const std::string_view config) {
        config_.assign(config.data(), config.size());
    }

    [[nodiscard]] const std::string &getConfig() const noexcept {
        return config_;
    }

    void setPunctuation(const bool enabled) noexcept {
        punctuationEnabled_ = enabled;
    }

    [[nodiscard]] bool punctuationEnabled() const noexcept {
        return punctuationEnabled_;
    }

    // ---------------------------
    // Conversion
    // ---------------------------

    // Converts the view's UTF-8 bytes using the stored config and punctuation
    // flag. Embedded NULs are preserved. On failure, returns lastError().
    // Requires the length-aware exports in the linked C API library.
    /**
     * Converts the entire UTF-8 view using the current configuration and
     * punctuation setting. Embedded NUL bytes are preserved. Both convert()
     * overloads return diagnostic text on native failure. Use
     * opencc_jieba_convert_utf8() directly for a separate success flag.
     */
    [[nodiscard]] std::string convert(const std::string_view input) const {
        return convertByName(input, config_, punctuationEnabled_);
    }

    // Uses the same byte-range and error handling with an explicit config and
    // punctuation setting. The config is validated even when input is empty.
    [[nodiscard]] std::string convert(
        const std::string_view input,
        const std::string_view config,
        const bool punctuation = false
    ) const {
        return convertByName(input, config, punctuation);
    }

    // Input must be NUL-terminated UTF-8 and remain alive for the entire call.
    // No intermediate input string is allocated or copied.
    // Null and empty input return an empty result without calling the C API.
    [[nodiscard]] std::string convert_cstr(const char *input) const {
        return convert_cstr(input, config_, punctuationEnabled_);
    }

    // Converts with an explicit config without changing the stored state.
    [[nodiscard]] std::string convert_cstr(
        const char *input,
        const std::string_view config,
        const bool punctuation = false
    ) const {
        if (!input || *input == '\0') return {};
        return convertByNameCstr(input, config, punctuation);
    }

    // Checks whether input appears Simplified or Traditional Chinese.
    //
    // Returns:
    //   0 = mixed / undetermined
    //   1 = Traditional
    //   2 = Simplified
    //  -1 = native error
    [[nodiscard]] int zhoCheck(const std::string_view input) const {
        if (input.empty()) return 0;
        const std::string in(input);
        return opencc_jieba_zho_check(instance_, in.c_str());
    }

    // ---------------------------
    // Compatibility normalization
    // ---------------------------

    // Normalizes CJK Compatibility Ideographs.
    [[nodiscard]] std::string normalizeCompat(const std::string_view input) const {
        if (input.empty()) return {};
        return transformString(input, opencc_jieba_normalize_compat);
    }

    // Applies CJK compatibility normalization plus the curated extended
    // Unicode compatibility mappings.
    [[nodiscard]] std::string normalizeCompatExtended(const std::string_view input) const {
        if (input.empty()) return {};
        return transformString(input, opencc_jieba_normalize_compat_extended);
    }

    /**
     * Normalize only curated Unicode compatibility and variant forms.
     * For example, 聼⽟神 becomes 聽玉神. This is not Unicode NFKC/NFKD;
     * CJK Compatibility Ideographs are preserved unless explicitly mapped
     * by the curated table. Use normalizeCompatExtended() for both tables.
     * Does not convert Simplified/Traditional text or modify this instance.
     * Returns an empty string for empty input. Native output is released
     * automatically; native failures return the last error text, matching
     * the other string transformation helpers.
     */
    [[nodiscard]] std::string normalizeUnicodeCompat(const std::string_view input) const {
        if (input.empty()) return {};
        return transformString(input, opencc_jieba_normalize_unicode_compat);
    }

    // Applies the built-in DeTofu display-compatibility fallback.
    [[nodiscard]] std::string detofu(
        const std::string_view input,
        const opencc_jieba_detofu_level_t level = OPENCC_JIEBA_DETOFU_EXT_B
    ) const {
        if (input.empty()) return {};

        const std::string in(input);
        return takeNativeString(opencc_jieba_detofu(instance_, in.c_str(), level));
    }

    // ---------------------------
    // Jieba segmentation
    // ---------------------------

    /**
     * Tokenizes a UTF-8 view, including embedded NULs, into owning offset records.
     * Offsets are zero-based and end-exclusive; start/end count Unicode scalar
     * values (not UTF-16 code units). Search may emit overlapping tokens.
     * Retrieve text with input.substr(token.byte_start, token.byte_end - token.byte_start)
     * while the original input remains valid and unchanged. Throws std::runtime_error
     * with the native diagnostic on failure; successful empty input returns an empty vector.
     */
    [[nodiscard]] std::vector<Token> tokenize(
        const std::string_view input,
        const TokenizeMode mode = TokenizeMode::Default,
        const bool hmm = true
    ) const {
        OpenccJiebaTokenBuffer buffer{};
        const std::unique_ptr<OpenccJiebaTokenBuffer, decltype(&opencc_jieba_token_buffer_free)>
            output(&buffer, opencc_jieba_token_buffer_free);
        if (!opencc_jieba_tokenize(instance_, input.data(), input.size(),
                                  static_cast<uint32_t>(mode), hmm, &buffer)) {
            std::string error = takeLastErrorText();
            if (error.empty() || error == "No error") {
                error = "Tokenization failed.";
            }
            throw std::runtime_error(error);
        }
        if (buffer.len == 0) return {};
        return {buffer.data, buffer.data + buffer.len};
    }

    [[nodiscard]] std::vector<std::string> cut(
        const std::string_view input,
        const bool hmm = true
    ) const {
        if (input.empty()) return {};

        const std::string in(input);
        char **result = opencc_jieba_cut(instance_, in.c_str(), hmm);
        return extractStringArray(result);
    }

    [[nodiscard]] std::vector<std::string> cutAll(
        const std::string_view input
    ) const {
        if (input.empty()) return {};

        const std::string in(input);
        char **result = opencc_jieba_cut_all(instance_, in.c_str());
        return extractStringArray(result);
    }

    [[nodiscard]] std::vector<std::string> cutForSearch(
        const std::string_view input,
        const bool hmm = true
    ) const {
        if (input.empty()) return {};

        const std::string in(input);
        char **result = opencc_jieba_cut_for_search(instance_, in.c_str(), hmm);
        return extractStringArray(result);
    }

    [[nodiscard]] std::string cutAndJoin(
        const std::string_view input,
        const bool hmm = true,
        const std::string_view delimiter = " "
    ) const {
        if (input.empty()) return {};

        const std::string in(input);
        const std::string delim(delimiter);

        return takeNativeString(
            opencc_jieba_cut_and_join(instance_, in.c_str(), hmm, delim.c_str()));
    }

    [[nodiscard]] std::vector<Tag> tag(
        const std::string_view input,
        const bool hmm = true
    ) const {
        if (input.empty()) return {};

        const std::string in(input);
        OpenccJiebaTag *array = opencc_jieba_tag(instance_, in.c_str(), hmm);
        if (!array) return {};

        try {
            std::vector<Tag> result;

            for (std::size_t i = 0;
                 array[i].word != nullptr || array[i].tag != nullptr;
                 ++i) {
                result.push_back({
                    array[i].word ? array[i].word : "",
                    array[i].tag ? array[i].tag : "",
                });
            }

            opencc_jieba_free_tag_array(array);
            return result;
        } catch (...) {
            opencc_jieba_free_tag_array(array);
            throw;
        }
    }

    // ---------------------------
    // Keyword extraction
    // ---------------------------

    [[nodiscard]] std::vector<std::string> extractKeywords(
        const std::string_view input,
        const std::size_t topK,
        const std::string_view method
    ) const {
        if (input.empty()) return {};

        const std::string in(input);
        const std::string methodOwned(method);

        char **result =
                opencc_jieba_keywords(instance_, in.c_str(), topK, methodOwned.c_str());

        return extractStringArray(result);
    }

    [[nodiscard]] std::vector<std::string> extractKeywords(
        const std::string_view input,
        const std::size_t topK,
        const std::string_view method,
        const std::string_view allowedPos
    ) const {
        if (input.empty()) return {};

        const std::string in(input);
        const std::string methodOwned(method);
        const std::string posOwned(allowedPos);

        char **result = opencc_jieba_keywords_pos(
            instance_,
            in.c_str(),
            topK,
            methodOwned.c_str(),
            posOwned.empty() ? nullptr : posOwned.c_str()
        );

        return extractStringArray(result);
    }

    [[nodiscard]] std::vector<std::string>
    extractKeywordsTextRank(const std::string_view input, const std::size_t topK) const {
        return extractKeywords(input, topK, "textrank");
    }

    [[nodiscard]] std::vector<std::string>
    extractKeywordsTfidf(const std::string_view input, const std::size_t topK) const {
        return extractKeywords(input, topK, "tfidf");
    }

    [[nodiscard]] std::vector<WeightedKeyword> extractKeywordsAndWeights(
        const std::string_view input,
        const std::size_t topK,
        const std::string_view method
    ) const {
        return extractKeywordsAndWeightsImpl(input, topK, method, {});
    }

    [[nodiscard]] std::vector<WeightedKeyword> extractKeywordsAndWeights(
        const std::string_view input,
        const std::size_t topK,
        const std::string_view method,
        const std::string_view allowedPos
    ) const {
        return extractKeywordsAndWeightsImpl(input, topK, method, allowedPos);
    }

    // ---------------------------
    // Native thread-local errors
    // ---------------------------

    // Returns and frees the calling thread's current native error string.
    //
    // Call on the same thread immediately after a failed C API call.
    [[nodiscard]] static std::string lastError() {
        const std::unique_ptr<char, decltype(&opencc_jieba_free_string)> err(
            opencc_jieba_last_error(), opencc_jieba_free_string);
        return err ? std::string(err.get()) : std::string{};
    }

    static void clearLastError() noexcept {
        opencc_jieba_clear_last_error();
    }

private:
    void *instance_ = nullptr;
    std::string config_ = "s2t";
    bool punctuationEnabled_ = false;

    [[nodiscard]] bool registerJiebaWord(
        decltype(&opencc_jieba_add_word) registerWord,
        std::string_view word,
        std::optional<std::size_t> freq,
        const std::optional<std::string_view> &tag
    ) const {
        const std::string wordOwned(word);
        const std::string tagOwned(tag.value_or(std::string_view{}));
        return registerWord(
            instance_, wordOwned.c_str(), freq.has_value(), freq.value_or(0),
            tag ? tagOwned.c_str() : nullptr
        );
    }

    using StringTransformFn = char *(*)(const void *, const char *);

    static void cleanupInstance(void *instance) noexcept {
        if (instance) {
            opencc_jieba_delete(instance);
        }
    }

    void cleanup() noexcept {
        cleanupInstance(instance_);
        instance_ = nullptr;
    }

    [[nodiscard]] static std::string takeLastErrorText() {
        return lastError();
    }

    [[nodiscard]] static void *requireInstance(
        void *instance,
        const char *fallbackMessage
    ) {
        if (instance) return instance;

        std::string error = lastError();
        if (error.empty() || error == "No error") {
            error = fallbackMessage;
        }

        throw std::runtime_error(error);
    }

    [[nodiscard]] static void *createDefault() {
        return requireInstance(
            opencc_jieba_new(),
            "Failed to initialize OpenCC-Jieba instance."
        );
    }

    [[nodiscard]] static std::vector<OpenccJiebaUserDictEntry>
    buildUserDictFfi(const std::vector<UserDictEntry> &entries) {
        std::vector<OpenccJiebaUserDictEntry> ffiEntries;
        ffiEntries.reserve(entries.size());

        for (const auto &[word, freq, tag]: entries) {
            ffiEntries.push_back({
                word.c_str(),
                freq,
                tag.empty() ? nullptr : tag.c_str(),
            });
        }

        return ffiEntries;
    }

    [[nodiscard]] static void *createWithUserDict(
        const std::vector<UserDictEntry> &entries
    ) {
        const auto ffiEntries = buildUserDictFfi(entries);

        return requireInstance(
            opencc_jieba_new_user_dict(
                ffiEntries.empty() ? nullptr : ffiEntries.data(),
                ffiEntries.size()
            ),
            "Failed to initialize OpenCC-Jieba instance with user dictionary."
        );
    }

    [[nodiscard]] static std::vector<std::vector<OpenccJiebaCustomPair> >
    buildCustomPairArrays(const std::vector<CustomDictSpec> &specs) {
        std::vector<std::vector<OpenccJiebaCustomPair> > ffiPairArrays;
        ffiPairArrays.reserve(specs.size());

        for (const CustomDictSpec &spec: specs) {
            std::vector<OpenccJiebaCustomPair> ffiPairs;
            ffiPairs.reserve(spec.pairs.size());

            for (const auto &[source, target]: spec.pairs) {
                ffiPairs.push_back({
                    source.c_str(),
                    target.c_str(),
                });
            }

            ffiPairArrays.push_back(std::move(ffiPairs));
        }

        return ffiPairArrays;
    }

    [[nodiscard]] static std::vector<OpenccJiebaCustomDictSpec>
    buildCustomSpecFfi(
        const std::vector<CustomDictSpec> &specs,
        const std::vector<std::vector<OpenccJiebaCustomPair> > &ffiPairArrays
    ) {
        std::vector<OpenccJiebaCustomDictSpec> ffiSpecs;
        ffiSpecs.reserve(specs.size());

        for (std::size_t i = 0; i < specs.size(); ++i) {
            const auto &ffiPairs = ffiPairArrays[i];

            ffiSpecs.push_back({
                specs[i].slot,
                specs[i].mode,
                ffiPairs.empty() ? nullptr : ffiPairs.data(),
                ffiPairs.size(),
            });
        }

        return ffiSpecs;
    }

    [[nodiscard]] static void *createWithCustomDicts(
        const std::vector<CustomDictSpec> &specs
    ) {
        const auto ffiPairArrays = buildCustomPairArrays(specs);
        const auto ffiSpecs = buildCustomSpecFfi(specs, ffiPairArrays);

        return requireInstance(
            opencc_jieba_new_custom(
                ffiSpecs.empty() ? nullptr : ffiSpecs.data(),
                ffiSpecs.size()
            ),
            "Failed to initialize OpenCC-Jieba instance with custom dictionaries."
        );
    }

    [[nodiscard]] static void *createWithUserDictAndCustom(
        const std::vector<UserDictEntry> &entries,
        const std::vector<CustomDictSpec> &specs
    ) {
        const auto ffiEntries = buildUserDictFfi(entries);
        const auto ffiPairArrays = buildCustomPairArrays(specs);
        const auto ffiSpecs = buildCustomSpecFfi(specs, ffiPairArrays);

        return requireInstance(
            opencc_jieba_new_user_dict_custom(
                ffiEntries.empty() ? nullptr : ffiEntries.data(),
                ffiEntries.size(),
                ffiSpecs.empty() ? nullptr : ffiSpecs.data(),
                ffiSpecs.size()
            ),
            "Failed to initialize OpenCC-Jieba instance with user and custom dictionaries."
        );
    }

    // Always release native strings, including when the owning copy throws.
    [[nodiscard]] static std::string takeNativeString(char *raw) {
        const std::unique_ptr<char, decltype(&opencc_jieba_free_string)> output(
            raw, opencc_jieba_free_string);
        if (!output) return takeLastErrorText();
        return {output.get()};
    }

    [[nodiscard]] std::string convertByName(
        const std::string_view input,
        const std::string_view config,
        const bool punctuation
    ) const {
        const std::string cfg(config);
        opencc_jieba_utf8_buffer_t buffer{};
        const std::unique_ptr<opencc_jieba_utf8_buffer_t,
                              decltype(&opencc_jieba_utf8_buffer_free)>
            output(&buffer, opencc_jieba_utf8_buffer_free);
        if (!opencc_jieba_convert_utf8(
                instance_, input.data(), input.size(), cfg.c_str(), punctuation, &buffer)) {
            return takeLastErrorText();
        }
        if (buffer.len == 0) return {};
        return {buffer.data, buffer.len};
    }

    [[nodiscard]] std::string convertByNameCstr(
        const char *input,
        const std::string_view config,
        const bool punctuation
    ) const {
        const std::string cfg(config);
        return takeNativeString(
            opencc_jieba_convert(instance_, input, cfg.c_str(), punctuation));
    }

    [[nodiscard]] std::string transformString(
        const std::string_view input,
        const StringTransformFn fn
    ) const {
        const std::string in(input);
        return takeNativeString(fn(instance_, in.c_str()));
    }

    [[nodiscard]] static std::vector<std::string>
    extractStringArray(char **array) {
        if (!array) return {};

        try {
            std::vector<std::string> result;

            for (std::size_t i = 0; array[i] != nullptr; ++i) {
                result.emplace_back(array[i]);
            }

            opencc_jieba_free_string_array(array);
            return result;
        } catch (...) {
            opencc_jieba_free_string_array(array);
            throw;
        }
    }

    [[nodiscard]] std::vector<WeightedKeyword> extractKeywordsAndWeightsImpl(
        const std::string_view input,
        const std::size_t topK,
        const std::string_view method,
        const std::string_view allowedPos
    ) const {
        if (input.empty()) return {};

        const std::string in(input);
        const std::string methodOwned(method);
        const std::string posOwned(allowedPos);

        std::size_t len = 0;
        char **keywords = nullptr;
        double *weights = nullptr;

        const int32_t code = posOwned.empty()
                                 ? opencc_jieba_keywords_and_weights(
                                     instance_,
                                     in.c_str(),
                                     topK,
                                     methodOwned.c_str(),
                                     &len,
                                     &keywords,
                                     &weights
                                 )
                                 : opencc_jieba_keywords_and_weights_pos(
                                     instance_,
                                     in.c_str(),
                                     topK,
                                     methodOwned.c_str(),
                                     posOwned.c_str(),
                                     &len,
                                     &keywords,
                                     &weights
                                 );

        if (code != 0) {
            std::string error = takeLastErrorText();
            if (error.empty() || error == "No error") {
                error = "Keyword extraction failed.";
            }
            throw std::runtime_error(error);
        }

        try {
            std::vector<WeightedKeyword> result;
            result.reserve(len);

            for (std::size_t i = 0; i < len; ++i) {
                result.push_back({
                    keywords[i] ? keywords[i] : "",
                    weights[i],
                });
            }

            opencc_jieba_free_keywords_and_weights(keywords, weights, len);
            return result;
        } catch (...) {
            opencc_jieba_free_keywords_and_weights(keywords, weights, len);
            throw;
        }
    }
};
