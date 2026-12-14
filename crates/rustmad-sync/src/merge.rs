//! Three-way merge of wiki pages (line based, `diffy`). A conflict keeps both versions
//! as quoted blocks, each headed by the node it came from.

pub struct Merged {
    pub text: String,
    pub conflict: bool,
}

fn quote(out: &mut String, node: &str, lines: &[&str]) {
    out.push_str(&format!("> **Version from {node}:**\n"));
    if lines.is_empty() {
        out.push_str("> *(no text)*\n");
    }
    for l in lines {
        let l = l.trim_end_matches('\n');
        if l.is_empty() {
            out.push_str(">\n");
        } else {
            out.push_str("> ");
            out.push_str(l);
            out.push('\n');
        }
    }
}

fn nl(s: &str) -> String {
    if s.is_empty() || s.ends_with('\n') {
        s.to_string()
    } else {
        format!("{s}\n")
    }
}

/// `ours` is this node's text, `theirs` the peer's.
pub fn three_way(base: &str, ours: &str, theirs: &str, our_node: &str, their_node: &str) -> Merged {
    let (base, ours, theirs) = (nl(base), nl(ours), nl(theirs));
    if ours == theirs {
        return Merged {
            text: ours,
            conflict: false,
        };
    }
    let raw = match diffy::merge(&base, &ours, &theirs) {
        Ok(t) => {
            return Merged {
                text: t,
                conflict: false,
            }
        }
        Err(t) => t,
    };
    // diffy marks conflicts as <<<<<<< ours / ||||||| original / ======= / >>>>>>> theirs.
    enum S {
        Text,
        Ours,
        Base,
        Theirs,
    }
    let mut out = String::new();
    let (mut a, mut b): (Vec<&str>, Vec<&str>) = (vec![], vec![]);
    let mut st = S::Text;
    for line in raw.split_inclusive('\n') {
        let bare = line.trim_end_matches('\n');
        match st {
            S::Text if bare.starts_with("<<<<<<<") => st = S::Ours,
            S::Text => out.push_str(line),
            S::Ours if bare.starts_with("|||||||") => st = S::Base,
            S::Ours | S::Base if bare == "=======" => st = S::Theirs,
            S::Ours => a.push(line),
            S::Base => {}
            S::Theirs if bare.starts_with(">>>>>>>") => {
                if !out.is_empty() && !out.ends_with("\n\n") {
                    out.push('\n');
                }
                quote(&mut out, our_node, &a);
                out.push('\n');
                quote(&mut out, their_node, &b);
                out.push('\n');
                a.clear();
                b.clear();
                st = S::Text;
            }
            S::Theirs => b.push(line),
        }
    }
    Merged {
        text: out,
        conflict: true,
    }
}
