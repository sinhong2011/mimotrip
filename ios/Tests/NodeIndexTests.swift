import Foundation
@main
struct NodeIndexTests {
    static func main() throws {
        func demo(_ label:String,_ input:String)->ProxyNode {
            ProxyNode(id:UUID(),name:label,host:"example.invalid",port:443,kind:"vless",transport:"tcp",security:"tls",link:input)
        }
        let udp = ProxyNode(id:UUID(),name:"QUIC",host:"example.invalid",port:443,
                            kind:"hysteria",transport:"hysteria",security:"tls",link:"sample")
        precondition(!udp.supportsTCPProbe && demo("Test","zero").supportsTCPProbe)
        let old = Data(#"{"nodes":[],"rules":"","mode":"proxy"}"#.utf8)
        var library = try JSONDecoder().decode(Library.self,from:old)
        let first = demo("First","one")
        let second = demo("Second","two")
        try library.replace([first,first,second],source:nil,details:nil,append:false)
        precondition(library.nodes.count == 2 && library.current?.id == first.id)
        library.star(second.id)
        library.remember(second.id)
        library.remember(second.id)
        library.selected = second.id
        try library.replace([demo("Rename","two"),demo("Third","three")],source:nil,details:nil,append:false)
        precondition(library.current?.name == "Rename" && library.current?.id == second.id)
        precondition(library.favorites == [second.id] && library.recent == [second.id])
        try library.replace([first,second],source:nil,details:nil,append:true)
        precondition(library.nodes.count == 3)
        do { try library.replace([first],source:nil,details:nil,append:true);fatalError() } catch InputError.duplicate {}
        do { try library.replace((0..<512).map{demo("Test","x\($0)")},source:nil,details:nil,append:true);fatalError() } catch InputError.tooMany {}
        precondition(library.nodes.count == 3 && library.current?.id == second.id)
        let info = SubscriptionInfo(userInfo:"upload=10; download=20; total=100; expire=2051222400",interval:" 12 ")
        precondition(info.remaining == 70 && info.hours == 12 && info.expires != nil)
        precondition(SubscriptionInfo(userInfo:"upload=1;download=18446744073709551615;total=20",interval:"0").remaining == 0)
        precondition(SubscriptionInfo(userInfo:"total=0",interval:"-1").remaining == nil)
        let group = try SmartGroup(name: "Demo", include: ["rename"])
        library.smartGroups = [group]
        library.selectedGroup = group.id
        precondition(library.activeGroup?.matches(library.current!) == true)
        let data = try JSONEncoder().encode(library)
        let copy = try JSONDecoder().decode(Library.self,from:data)
        precondition(copy.nodes == library.nodes && copy.favorites == library.favorites && copy.activeGroup == group)
        try library.replace([first],source:"https://example.invalid/test",details:info,append:false)
        precondition(library.recent?.isEmpty == true && library.favorites?.isEmpty == true)
        do {try library.replace([second],source:nil,details:nil,append:true);fatalError()} catch InputError.invalid {}
        library.star(first.id)
        let review = try SubscriptionChange(prior:library,nodes:[second,second],url:"https://example.invalid/test",info:nil)
        precondition(review.lostFavorites == 1 && review.losesSelection && review.removed.count == 1 && review.added.count == 1)
        precondition(library.current?.id == first.id)
        try review.apply(to:&library)
        precondition(library.current?.id == second.id && library.nodes.count == 1)
        do { try review.apply(to:&library);fatalError() } catch InputError.invalid {}
        var local = Library()
        try local.replace([first], source: nil, details: nil, append: false)
        let draft = try ImportDraft(prior:local, incoming:[first,second,second], source:nil, details:nil)
        precondition(local.nodes.count == 1 && draft.duplicates == 1 && draft.added == 1 && draft.canAppend)
        let connected = local
        try draft.apply(to:&local, append:true)
        precondition(local.preservesConnection(of: connected))
        var changed = local
        try changed.edit(second, source: nil, to: demo("New", "other"))
        precondition(changed.preservesConnection(of: connected))
        try changed.edit(first, source: nil, to: demo("Same ID", "different"))
        precondition(!changed.preservesConnection(of: connected))
        changed = local
        changed.selected = second.id
        precondition(!changed.preservesConnection(of: connected))
        changed = local
        changed.rules = "MATCH,REJECT"
        precondition(!changed.preservesConnection(of: connected))
        changed = local
        changed.preferred = .xray
        precondition(!changed.preservesConnection(of: connected))
        changed = local
        changed.mode = .direct
        precondition(!changed.preservesConnection(of: connected))
        precondition(local.nodes.count == 2 && local.selected == first.id)
        do { try draft.apply(to:&local, append:false); fatalError() } catch InputError.invalid {}
        let remote = try ImportDraft(prior:local, incoming:[second], source:"https://example.test/sample", details:info)
        precondition(!remote.canAppend)
        do { try remote.apply(to:&local, append:true); fatalError() } catch InputError.invalid {}
        try remote.apply(to:&local, append:false)
        precondition(local.url == remote.url && local.subscriptionInfo?.remaining == 70)

        // A link change retains the chosen node, favorites and recents. Drafts
        // produced before the edit must not silently undo it despite a stable ID.
        let source = remote.url!
        local.star(second.id)
        local.remember(second.id)
        let stale = try SubscriptionChange(prior:local,nodes:[second],url:source,info:info)
        let staleImport = try ImportDraft(prior:local,incoming:[first],source:nil,details:nil)
        try local.edit(second,source:source,to:demo("Local","changed"))
        precondition(local.current?.name == "Local" && local.current?.id == second.id)
        precondition(local.favorites == [second.id] && local.recent == [second.id])
        precondition(local.localEdits == [second.id] && local.url == source)
        do {try stale.apply(to:&local);fatalError()} catch InputError.invalid {}
        do {try staleImport.apply(to:&local,append:false);fatalError()} catch InputError.invalid {}
        do {try local.edit(second,source:source,to:first);fatalError()} catch InputError.invalid {}
        let persisted = try JSONEncoder().encode(local)
        local = try JSONDecoder().decode(Library.self,from:persisted)
        let refreshed = try SubscriptionChange(prior:local,nodes:[second],url:source,info:info)
        precondition(refreshed.added.count == 1 && refreshed.removed.isEmpty && !refreshed.losesSelection)
        try refreshed.apply(to:&local)
        precondition(local.nodes.map(\.name) == ["Second","Local"] && local.current?.name == "Local")
        precondition(Set(local.nodes.map(\.id)).count == 2 && local.favorites == [second.id])
        let current = local.current!
        do {try local.edit(current,source:nil,to:first);fatalError()} catch InputError.invalid {}
        do {try local.edit(current,source:source,to:second);fatalError()} catch InputError.duplicate {}
        precondition(local.current == current)
        try local.edit(current,source:source,to:demo("Renamed","changed"))
        let alias = try SubscriptionChange(prior:local,nodes:[demo("Provider","changed")],url:source,info:info)
        try alias.apply(to:&local)
        precondition(local.nodes.count == 1 && local.current?.name == "Renamed")
        let large = (0..<512).map { demo("Node","record\($0)") }
        do {try local.replace(large,source:source,details:nil,append:false);fatalError()} catch InputError.tooMany {}
        precondition(local.nodes.count == 1 && local.current?.name == "Renamed")
        try local.replace([first],source:nil,details:nil,append:false)
        precondition(local.localEdits == nil && local.nodes == [first])
        try local.edit(first,source:nil,to:demo("Edited","edited"))
        precondition(local.selected == first.id && local.current?.link == "edited" && local.localEdits == nil)

        var subscribed = Library()
        try subscribed.replace([first],source:source,details:info,append:false)
        // The single-node primary action is intentionally different from
        // "Add only". Selection never rewrites a rule or switches routing mode.
        for mode in Route.allCases {
            var prior = subscribed
            prior.mode = mode
            prior.rules = "DOMAIN,one.example.test,PROXY\nMATCH,DIRECT"
            prior.preferred = .xray
            prior.star(first.id)
            prior.additionalFeeds = [.init(url: "https://extra.example.test/")]
            let preview = try ImportDraft(prior: prior, incoming: [second], source: nil, details: nil)
            precondition(preview.single == second && preview.existing == nil && preview.canAppend)
            let selected = try preview.applying(.selectSingle, to: prior, active: false)
            precondition(selected.current == second && selected.nodes == [first, second])
            precondition(selected.recent?.first == second.id && selected.favorites == [first.id])
            precondition(selected.subscriptions == prior.subscriptions && selected.localEdits == [second.id])
            precondition(selected.source(for: second.id) == nil && selected.source(for: first.id) == source)
            precondition(selected.mode == mode && selected.rules == prior.rules && selected.preferred == prior.preferred)
            let only = try preview.applying(.addOnly, to: prior, active: true)
            precondition(only.current == first && only.nodes == [first, second])
            precondition(only.preservesConnection(of: prior))
            do { _ = try preview.applying(.selectSingle, to: prior, active: true); fatalError() } catch InputError.invalid {}
            do { _ = try preview.applying(.replace, to: prior, active: true); fatalError() } catch InputError.invalid {}
            do { _ = try preview.applying(.selectSingle, to: only, active: false); fatalError() } catch InputError.invalid {}
            let duplicate = try ImportDraft(prior: only, incoming: [demo("QR alias", "two")], source: nil, details: nil)
            precondition(duplicate.existing == second && !duplicate.canAppend)
            let retained = try duplicate.applying(.selectSingle, to: only, active: false)
            precondition(retained.current == second && retained.nodes == only.nodes && retained.subscriptions == prior.subscriptions)
            do { _ = try duplicate.applying(.replace, to: only, active: false); fatalError() } catch InputError.duplicate {}
            do { _ = try duplicate.applying(.selectSingle, to: only, active: true); fatalError() } catch InputError.invalid {}
        }
        let empty = Library()
        let firstScan = try ImportDraft(prior: empty, incoming: [first], source: nil, details: nil)
        let firstAdded = try firstScan.applying(.selectSingle, to: empty, active: false)
        precondition(firstAdded.current == first && firstAdded.nodes == [first])
        let singleFeed = try ImportDraft(prior: empty, incoming: [first], source: source, details: info)
        precondition(singleFeed.single == nil)
        do { _ = try singleFeed.applying(.selectSingle, to: empty, active: false); fatalError() } catch InputError.invalid {}
        let manual = try ImportDraft(prior:subscribed,incoming:[second],source:nil,details:nil,manual:true)
        precondition(manual.canAppend && subscribed.nodes == [first])
        try manual.apply(to:&subscribed,append:true)
        precondition(subscribed.url == source && subscribed.subscriptionInfo?.remaining == 70)
        precondition(subscribed.current == first && subscribed.nodes == [first,second])
        precondition(subscribed.localEdits == [second.id])
        do {try manual.apply(to:&subscribed,append:true);fatalError()} catch InputError.invalid {}
        let keep = try SubscriptionChange(prior:subscribed,nodes:[first],url:source,info:info)
        try keep.apply(to:&subscribed)
        precondition(subscribed.nodes == [first,second])
        do {
            _ = try ImportDraft(prior:subscribed,incoming:[second],source:nil,details:nil,manual:true)
            fatalError()
        } catch InputError.duplicate {}
        do {
            _ = try ImportDraft(prior:subscribed,incoming:[first,second],source:nil,details:nil,manual:true)
            fatalError()
        } catch InputError.invalid {}
        try subscribed.replace(large,source:nil,details:nil,append:false)
        do {
            _ = try ImportDraft(prior:subscribed,incoming:[first],source:nil,details:nil,manual:true)
            fatalError()
        } catch InputError.tooMany {}
        print("NodeIndexTests passed")
    }
}
