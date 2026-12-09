use super::*;
use jieba_rs::{HmmModel, TokenizeMode};
use opencc_jieba_rs::OpenccConfig;
use std::io::{self, Write};

const DICT: &str = "和 50 v\n和尚 10 n\n尚未 100 d\n未 5 d\n龘龘 0 zero\n龘 0 zero\n南京 0 nz\n南京市 101 ns\n京市 8 n\n市 5 n\n量子茶壺 300 tag\n茶壺\nAPI-foo 12 connector\n𠀀臺灣 12 custom\n";
const EDGE: &str = "和尚未龘龘 南京市 量子茶壺 杭研 硕士 API-foo WES-5.4.5 𠀀臺灣🙂\r\n";

pub(super) fn run(mode: &str) -> bool {
    match mode {
        "--direct-route-snapshot" => snapshot(),
        "--direct-route-review" => review(),
        _ => return false,
    }
    true
}

fn snapshot() {
    let mut out = io::BufWriter::new(io::stdout().lock());
    let mut embedded = Jieba::new();
    embedded.load_dict(&mut DICT.as_bytes()).unwrap();
    let mut custom = Jieba::with_dict(&mut DICT.as_bytes()).unwrap();
    custom.set_hmm_model(
        HmmModel::load(&mut include_bytes!("../src/jieba_rs/hmm.model").as_slice()).unwrap(),
    );
    let zero = Jieba::with_dict(&mut "龘龘 0 zero\n龘 0 one\n南京\n".as_bytes()).unwrap();
    let long = "和尚未南京市𠀀臺灣自然語言處理".repeat(4096);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(4)
        .build()
        .unwrap();
    let serial = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap();
    let mut public = OpenCC::new();
    public
        .add_word("量子茶壺", Some(1000), Some("tag"))
        .unwrap();
    public.add_word("的", Some(0), None).unwrap();
    for text in ["", SIMP, TRAD, MIXED, EDGE, &EDGE.repeat(128), &long] {
        for config in OpenccConfig::ALL {
            for punctuation in [false, true] {
                for workers in [&serial, &pool] {
                    writeln!(
                        out,
                        "{:?}",
                        workers.install(|| public.convert_with_config(text, config, punctuation))
                    )
                    .unwrap();
                }
            }
        }
    }
    let alphabet: Vec<_> = "和尚未龘南京市量子茶壺𠀀臺灣ABC-_。.🙂\r\n"
        .chars()
        .collect();
    let mut state = 41283u32;
    let mut random = Vec::new();
    for i in 0..512 {
        let word: String = (0..i % 81)
            .map(|_| {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                alphabet[(state >> 12) as usize % alphabet.len()]
            })
            .collect();
        random.push(word);
    }
    for j in [&Jieba::new(), &embedded, &custom, &zero, &Jieba::empty()] {
        for text in ["", SIMP, TRAD, MIXED, EDGE, &long]
            .into_iter()
            .chain(random.iter().map(String::as_str))
        {
            writeln!(out, "{:?}", j.cut_all(text)).unwrap();
            for hmm in [false, true] {
                let cut = j.cut(text, hmm);
                let mut stream = Vec::new();
                j.cut_words(text, hmm, |w, n| stream.push((w, n)));
                assert_eq!(
                    stream,
                    cut.iter()
                        .map(|t| (t.word, t.end - t.start))
                        .collect::<Vec<_>>()
                );
                writeln!(out, "{cut:?} {stream:?}").unwrap();
                writeln!(out, "{:?}", j.tag(text, hmm)).unwrap();
                for mode in [TokenizeMode::Default, TokenizeMode::Search] {
                    writeln!(out, "{:?}", j.tokenize(text, mode, hmm)).unwrap();
                }
            }
        }
    }
    out.flush().unwrap();
}

fn review() {
    println!("{CSV_HEADER}");
    let novel = std::fs::read_to_string("benchmarks/ChangFeng_Simp.txt").unwrap();
    let core = Jieba::new();
    let mut custom = core.clone();
    custom.load_dict(&mut DICT.as_bytes()).unwrap();
    let public = OpenCC::new();
    let tfidf = TfIdf::default();
    let textrank = TextRank::default();
    let pools = [1, 4].map(|n| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(n)
            .build()
            .unwrap()
    });
    let long = "和尚未南京市𠀀臺灣自然語言處理".repeat(8192);
    let inputs = [
        ("simp.short", SIMP, &core),
        ("trad.medium", &TRAD.repeat(128), &core),
        ("mixed.medium", &MIXED.repeat(128), &core),
        ("novel.large", novel.as_str(), &core),
        ("overlap.long", long.as_str(), &custom),
    ];
    bench("init.jieba", 0, || {
        black_box(Jieba::new());
    });
    bench("init.opencc", 0, || {
        black_box(OpenCC::new());
    });
    for (label, input, jieba) in inputs {
        for hmm in [false, true] {
            bench(&format!("{label}.cut.{hmm}"), input.len(), || {
                black_box(jieba.cut(black_box(input), hmm));
            });
            bench(&format!("{label}.stream.{hmm}"), input.len(), || {
                jieba.cut_words(black_box(input), hmm, |w, n| {
                    black_box((w, n));
                });
            });
        }
        bench(&format!("{label}.search"), input.len(), || {
            black_box(jieba.cut_for_search(black_box(input), true));
        });
        bench(&format!("{label}.tag"), input.len(), || {
            black_box(jieba.tag(black_box(input), true));
        });
        for (name, extractor) in [
            ("tfidf", &tfidf as &dyn KeywordExtract),
            ("textrank", &textrank),
        ] {
            bench(&format!("{label}.{name}"), input.len(), || {
                black_box(extractor.extract_keywords(jieba, black_box(input), 10, &[]));
            });
        }
        for (pool, name) in pools.iter().zip(["serial", "parallel"]) {
            pool.install(|| {
                bench(&format!("{label}.convert.{name}"), input.len(), || {
                    black_box(public.convert(black_box(input), "s2twp", false));
                })
            });
        }
        for hmm in [false, true] {
            let (calls, bytes, retained) = std::thread::scope(|scope| {
                scope
                    .spawn(|| {
                        let (calls, bytes) = allocations(|| {
                            jieba.cut_words(input, hmm, |w, n| {
                                black_box((w, n));
                            });
                        });
                        (calls, bytes, LIVE.load(Relaxed))
                    })
                    .join()
                    .unwrap()
            });
            eprintln!("{label}.scratch.{hmm},{calls},{bytes},{retained}");
        }
    }
}
