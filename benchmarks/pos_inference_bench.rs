use super::*;

#[path = "../src/jieba_rs/posseg.rs"]
mod model;

const POS_TEXT: &str = "杭研小明毕业于科学院，張尧經理在臺北研究量子茶壺。龘靐齉爩。";

pub(super) fn run(mode: &str) -> bool {
    match mode {
        "--pos-cold" => {
            let jieba = Jieba::empty();
            once("pos.cold_model", || {
                black_box(jieba.tag(POS_TEXT, true));
            });
        }
        "--pos-review" => review(),
        _ => return false,
    }
    true
}

fn review() {
    println!("{CSV_HEADER}");
    let exe = std::env::current_exe().unwrap();
    for _ in 0..SAMPLES {
        let output = std::process::Command::new(&exe)
            .arg("--pos-cold")
            .output()
            .unwrap();
        assert!(output.status.success());
        print!("{}", String::from_utf8(output.stdout).unwrap());
    }
    let empty = Jieba::empty();
    // Initialize the shared POS model before measuring fresh-thread inference.
    drop(empty.tag("好", false));
    let mut cold = Vec::new();
    for _ in 0..SAMPLES * 3 {
        cold.push(std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    // Warm segmentation scratch without invoking CJK POS inference.
                    drop(empty.tag("ASCII", true));
                    let start = Instant::now();
                    black_box(empty.tag(POS_TEXT, true));
                    start.elapsed().as_nanos() as f64
                })
                .join()
                .unwrap()
        }));
    }
    row("pos.fresh_thread", POS_TEXT.len(), 1, cold, (0, 0));

    let unique: String = (0x4e00..0x4e00 + 10_000)
        .map(|cp| char::from_u32(cp).unwrap())
        .collect();
    let separated: String = unique.chars().flat_map(|ch| [ch, ' ']).collect();
    let repeated = POS_TEXT.repeat(64);
    for hmm in [false, true] {
        for (label, input) in [("repeated", &repeated), ("unique", &separated)] {
            bench(&format!("pos.{label}.{hmm}"), input.len(), || {
                black_box(empty.tag(black_box(input), hmm));
            });
        }
    }

    // Call the vendored POS model directly to control the exact words sent to
    // inference independently of HMM segmentation.
    let compounds: Vec<_> = unique.chars().map(|ch| format!("龘{ch}")).collect();
    bench("pos.unique_compound_inference", 6 * compounds.len(), || {
        for word in &compounds {
            black_box(model::guess_tag(black_box(word)));
        }
    });

    let core = Jieba::new();
    let public = OpenCC::new();
    let tfidf = TfIdf::default();
    let textrank = TextRank::default();
    let pools = [1, 4].map(|workers| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap()
    });
    for (name, text) in [("simp", SIMP), ("trad", TRAD), ("mixed", MIXED)] {
        let input = format!("{text}{POS_TEXT}").repeat(96);
        for (filter, pos) in [("all", &[][..]), ("filtered", &["n", "ns", "eng"][..])] {
            for (method, extractor) in [
                ("tfidf", &tfidf as &dyn KeywordExtract),
                ("textrank", &textrank as &dyn KeywordExtract),
            ] {
                bench(&format!("{method}.{name}.{filter}"), input.len(), || {
                    black_box(extractor.extract_keywords(&core, black_box(&input), 10, pos));
                });
            }
        }
        bench(&format!("cut.{name}"), input.len(), || {
            black_box(core.cut(black_box(&input), true));
        });
        for (workers, pool) in ["serial", "parallel"].into_iter().zip(&pools) {
            pool.install(|| {
                bench(&format!("convert.{name}.{workers}"), input.len(), || {
                    black_box(public.convert(black_box(&input), "s2t", false));
                });
            });
        }
    }
}
