import Darwin
import Foundation

// Check the route selected by the OS for an unbound UDP socket. No datagram
// goes on the wire. An address match is evidence about this destination only.
enum WANRoute {
    static func check(_ host:String, family:Int32) -> String {
        var hint = addrinfo()
        hint.ai_family = family
        hint.ai_socktype = SOCK_DGRAM
        hint.ai_flags = AI_NUMERICHOST | AI_NUMERICSERV
        var result: UnsafeMutablePointer<addrinfo>?
        guard getaddrinfo(host, "53", &hint, &result) == 0, let destination = result else { return "unknown" }
        defer { freeaddrinfo(destination) }
        let fd = socket(family, SOCK_DGRAM, 0)
        guard fd >= 0 else { return "unknown" }
        defer { close(fd) }
        guard Darwin.connect(fd,destination.pointee.ai_addr,destination.pointee.ai_addrlen) == 0 else {
            return "unreachable"
        }
        var address = sockaddr_storage()
        var size = socklen_t(MemoryLayout.size(ofValue:address))
        return withUnsafeMutablePointer(to:&address) { pointer -> String in
            pointer.withMemoryRebound(to:sockaddr.self,capacity:1) { src in
                guard getsockname(fd,src,&size) == 0 else { return "unknown" }
                var literal = [CChar](repeating:0,count:Int(NI_MAXHOST))
                guard getnameinfo(src,size,&literal,socklen_t(literal.count),nil,0,NI_NUMERICHOST) == 0 else {return "unknown"}
                return ["198.18.0.1","fd5c:1c55:74c2::1"].contains(String(cString:literal)) ? "tun" : "other"
            }
        }
    }
    static func routes() -> [String:String] {
        ["dns1":check("1.1.1.1",family:AF_INET),"dns2":check("1.0.0.1",family:AF_INET),
         "v4":check("8.8.8.8",family:AF_INET),"v6":check("2606:4700:4700::1111",family:AF_INET6)]
    }
}
