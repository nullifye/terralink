import AppKit
import Foundation

/// Finds web links, email addresses and phone numbers in message text (NSDataDetector) and turns them
/// into clickable, underlined runs. Results are cached per text, because SwiftUI redraws bubbles often.
enum MessageLinks {
    struct Link {
        enum Kind {
            case web, email, phone
            var copyLabel: String {
                switch self {
                case .web: return "Copy Link"
                case .email: return "Copy Email"
                case .phone: return "Copy Phone Number"
                }
            }
            var symbol: String {
                switch self {
                case .web: return "link"
                case .email: return "envelope"
                case .phone: return "phone"
                }
            }
        }
        let kind: Kind
        let value: String
        let url: URL
    }

    struct Result {
        let text: AttributedString
        let links: [Link]
    }

    private final class Box { let result: Result; init(_ r: Result) { result = r } }
    private static let cache: NSCache<NSString, Box> = {
        let c = NSCache<NSString, Box>()
        c.countLimit = 500
        return c
    }()
    private static let detector = try? NSDataDetector(
        types: NSTextCheckingResult.CheckingType.link.rawValue | NSTextCheckingResult.CheckingType.phoneNumber.rawValue
    )
    private static let allowedSchemes: Set<String> = ["http", "https", "mailto", "tel"]

    static func detect(_ text: String) -> Result {
        if let hit = cache.object(forKey: text as NSString) { return hit.result }
        var attr = AttributedString(text)
        var links: [Link] = []
        let matches = detector?.matches(in: text, range: NSRange(text.startIndex..., in: text)) ?? []
        for m in matches {
            guard let range = Range(m.range, in: text) else { continue }
            let value = String(text[range])
            let link: Link?
            if m.resultType == .phoneNumber, let number = m.phoneNumber {
                let digits = number.filter { "+0123456789".contains($0) }
                // Real phone numbers have 7+ digits; this skips ports and short codes like "45001".
                link = digits.filter(\.isNumber).count >= 7
                    ? URL(string: "tel:\(digits)").map { Link(kind: .phone, value: value, url: $0) }
                    : nil
            } else if let url = m.url, let scheme = url.scheme?.lowercased(), allowedSchemes.contains(scheme) {
                link = Link(kind: scheme == "mailto" ? .email : .web, value: value, url: url)
            } else {
                link = nil
            }
            guard let link, let lower = AttributedString.Index(range.lowerBound, within: attr),
                  let upper = AttributedString.Index(range.upperBound, within: attr) else { continue }
            attr[lower..<upper].link = link.url
            attr[lower..<upper].underlineStyle = .single
            links.append(link)
        }
        var seen = Set<URL>()
        let result = Result(text: attr, links: links.filter { seen.insert($0.url).inserted })
        cache.setObject(Box(result), forKey: text as NSString)
        return result
    }

    static func copy(_ string: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(string, forType: .string)
    }
}
