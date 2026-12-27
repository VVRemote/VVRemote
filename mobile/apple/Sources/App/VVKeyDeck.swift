import SwiftUI

/// Standard PC keyboard positions use the same HID mapping as external keyboards.
struct VVKeyDeck: View {
    struct Key: Identifiable {
        let id: Int
        let caption: String
        let width: CGFloat
        init(_ id: Int, _ caption: String, _ width: CGFloat = 44) {
            self.id = id
            self.caption = caption
            self.width = width
        }
        var modifier: Bool { (224...231).contains(id) }
    }
    static func letters(_ text: String) -> [Key] {
        text.utf8.map { Key(Int($0) - 65 + 4, String(UnicodeScalar($0))) }
    }

    static let main: [[Key]] = [
        [Key(41,"Esc")] + (1...12).map { Key(57+$0, "F\($0)") },
        [Key(53,"~")] + (1...9).map { Key(29+$0, String($0)) } + [Key(39,"0"),Key(45,"-"),Key(46,"="),Key(42,"⌫",74)],
        [Key(43,"Tab",60)] + letters("QWERTYUIOP") + [Key(47,"["),Key(48,"]"),Key(49,"\\",58)],
        [Key(57,"Caps",76)] + letters("ASDFGHJKL") + [Key(51,";"),Key(52,"'"),Key(40,"Enter",88)],
        [Key(225,"Shift",94)] + letters("ZXCVBNM") + [Key(54,","),Key(55,"."),Key(56,"/"),Key(229,"Shift",118)],
        [Key(224,"Ctrl",60),Key(227,"Win",54),Key(226,"Alt",54),Key(44,"Space",258),
         Key(230,"Alt",54),Key(231,"Win",54),Key(101,"Menu",60),Key(228,"Ctrl",60)]
    ]
    static let extended: [[Key]] = [
        [Key(70,"PrtSc",63),Key(71,"ScrLk",63),Key(72,"Pause",63)],
        [Key(73,"Ins",63),Key(74,"Home",63),Key(75,"PgUp",63)],
        [Key(76,"Del",63),Key(77,"End",63),Key(78,"PgDn",63)],
        [Key(82,"↑",63)],
        [Key(80,"←",63),Key(81,"↓",63),Key(79,"→",63)]
    ]
    static let number: [[Key]] = [
        [Key(83,"Num"),Key(84,"/"),Key(85,"×"),Key(86,"−")],
        [Key(95,"7"),Key(96,"8"),Key(97,"9"),Key(87,"+")],
        [Key(92,"4"),Key(93,"5"),Key(94,"6")],
        [Key(89,"1"),Key(90,"2"),Key(91,"3")],
        [Key(98,"0",94),Key(99,"."),Key(88,"↵")]
    ]

    let session: VVSession
    let close: () -> Void
    @State private var numeric = false
    @State private var combine = false
    @State private var held: [Int] = []

    private func tap(_ entry: Key) {
        if combine && entry.modifier {
            if held.contains(entry.id) { held.removeAll { $0 == entry.id } }
            else { held.append(entry.id) }
            return
        }
        let keys = (held + [entry.id]).compactMap { InputMapping.key($0) }
        session.tapKeys(keys)
        held = []
    }

    private func keys(_ rows: [[Key]]) -> some View {
        VStack(spacing: 5) {
            ForEach(rows.indices, id: \.self) { row in
                HStack(spacing: 5) {
                    ForEach(rows[row]) { entry in
                        Button { tap(entry) } label: {
                            Text(verbatim: entry.caption).font(.system(.callout, design: .rounded).weight(.medium))
                                .lineLimit(1).minimumScaleFactor(0.75)
                                .frame(width: entry.width, height: 44)
                                .background(held.contains(entry.id) ? Color.accentColor : Color(uiColor: .secondarySystemGroupedBackground),
                                            in: RoundedRectangle(cornerRadius: 8))
                                .foregroundStyle(held.contains(entry.id) ? Color.white : Color.primary)
                        }.buttonStyle(.plain).accessibilityAddTraits(held.contains(entry.id) ? .isSelected : [])
                    }
                }
            }
        }
    }

    var body: some View {
        VStack(spacing: 8) {
            HStack {
                Picker("keyboard.layout", selection: $numeric) {
                    Text("keyboard.main").tag(false)
                    Text("keyboard.numbers").tag(true)
                }.pickerStyle(.segmented).frame(maxWidth: 230)
                Spacer()
                Button("action.done", action: close).buttonStyle(.borderedProminent)
            }
            Toggle("keyboard.combo", isOn: $combine)
                .onChange(of: combine) { held = [] }
            if !held.isEmpty {
                Button {
                    held = []
                } label: {
                    let caps = Self.main.flatMap { $0 }.filter { held.contains($0.id) }
                    Label(caps.map(\.caption).joined(separator: " + "), systemImage: "xmark.circle")
                }
            }
            ScrollView([.horizontal, .vertical]) {
                if numeric {
                    HStack(spacing: 18) { keys(Self.extended); keys(Self.number) }
                } else {
                    keys(Self.main)
                }
            }
            .frame(maxHeight: 290)
        }
        .padding(14)
        .frame(maxWidth: 760)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 18))
    }
}
