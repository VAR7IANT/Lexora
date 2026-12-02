//! 服务器认证挑战的签名消息（§6）：`"lexora/auth/v1" ‖ 0 ‖ server_origin ‖ 0 ‖ challenge`。
//! 绑定服务器来源，防止一台服务器把挑战转发给另一台。

pub fn challenge_message(server_origin: &str, challenge: &[u8; 32]) -> Vec<u8> {
    let mut m = b"lexora/auth/v1\0".to_vec();
    m.extend_from_slice(server_origin.as_bytes());
    m.push(0);
    m.extend_from_slice(challenge);
    m
}
