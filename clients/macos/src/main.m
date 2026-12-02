#import <Cocoa/Cocoa.h>
#import <Carbon/Carbon.h>
#import <InputMethodKit/InputMethodKit.h>
#import "lexora.h"

@interface LexoraInputController : IMKInputController
@end

@implementation LexoraInputController {
    uint64_t _session;
    IMKCandidates *_panel;
    NSArray<NSString *> *_choices;
    BOOL _marked;
}

- (void)activateServer:(id)sender {
    [super activateServer:sender];
    if (!_session && lexora_abi_version() == 1) {
        NSString *path = [[NSBundle.mainBundle resourcePath] stringByAppendingPathComponent:@"rime"];
        NSData *bytes = [path dataUsingEncoding:NSUTF8StringEncoding];
        lexora_open(bytes.bytes, (uint32_t)bytes.length, &_session);
    }
    if (!_panel) {
        _panel = [[IMKCandidates alloc] initWithServer:[self server]
                                             panelType:kIMKSingleColumnScrollingCandidatePanel];
    }
}

- (void)deactivateServer:(id)sender {
    [self reset:sender];
    [super deactivateServer:sender];
}

- (void)dealloc {
    if (_session) lexora_close(_session);
}

- (NSString *)text:(uint32_t)kind index:(uint32_t)index {
    uint32_t count = 0;
    if (lexora_text(_session, kind, index, NULL, 0, &count) != LEXORA_BUFFER) return @"";
    NSMutableData *data = [NSMutableData dataWithLength:count];
    if (lexora_text(_session, kind, index, data.mutableBytes, count, &count) != LEXORA_OK) return @"";
    return [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding] ?: @"";
}

- (void)reset:(id)client {
    if (_session) lexora_reset(_session);
    [_panel hide];
    _choices = nil;
    if (_marked && [client respondsToSelector:@selector(setMarkedText:selectionRange:replacementRange:)])
        [client setMarkedText:@"" selectionRange:NSMakeRange(0, 0)
             replacementRange:NSMakeRange(NSNotFound, NSNotFound)];
    _marked = NO;
}

- (BOOL)apply:(uint32_t)kind value:(uint32_t)value client:(id)client {
    lexora_state state = {0};
    if (lexora_event(_session, kind, value, &state) != LEXORA_OK) {
        [self reset:client];
        return NO;
    }
    if (!(state.flags & LEXORA_HANDLED)) {
        if (_marked) [self reset:client];
        return NO;
    }
    if (state.flags & LEXORA_HAS_COMMIT) {
        NSString *commit = [self text:LEXORA_COMMIT index:0];
        if (!commit.length || ![client respondsToSelector:@selector(insertText:replacementRange:)]) {
            lexora_finish_commit(_session, 0);
            [self reset:client];
            return NO;
        }
        [client insertText:commit replacementRange:NSMakeRange(NSNotFound, NSNotFound)];
        _marked = NO;
        lexora_finish_commit(_session, 1);
        [self reset:client];
    } else if (state.flags & LEXORA_COMPOSING) {
        NSString *preedit = [self text:LEXORA_PREEDIT index:0];
        if (!preedit.length || ![client respondsToSelector:@selector(setMarkedText:selectionRange:replacementRange:)]) {
            [self reset:client];
            return NO;
        }
        [client setMarkedText:preedit selectionRange:NSMakeRange(preedit.length, 0)
             replacementRange:NSMakeRange(NSNotFound, NSNotFound)];
        _marked = YES;
        NSMutableArray<NSString *> *rows = [NSMutableArray arrayWithCapacity:state.candidate_count];
        for (uint32_t i = 0; i < state.candidate_count; ++i)
            [rows addObject:[self text:LEXORA_CANDIDATE index:i]];
        _choices = rows;
        if (rows.count) {
            [_panel updateCandidates];
            [_panel show:kIMKLocateCandidatesBelowHint];
        } else {
            [_panel hide];
        }
    } else {
        [self reset:client];
    }
    return YES;
}

- (BOOL)handleEvent:(NSEvent *)event client:(id)client {
    if (!_session || event.type != NSEventTypeKeyDown) return NO;
    if (IsSecureEventInputEnabled()) {
        [self reset:client];
        lexora_set_scope(_session, LEXORA_SENSITIVE);
        return NO;
    }
    lexora_set_scope(_session, LEXORA_UNKNOWN);
    const NSEventModifierFlags modifiers = event.modifierFlags & NSEventModifierFlagDeviceIndependentFlagsMask;
    if (event.keyCode == 49 && (modifiers & NSEventModifierFlagOption) &&
        !(modifiers & (NSEventModifierFlagCommand | NSEventModifierFlagControl | NSEventModifierFlagShift)))
        return [self apply:LEXORA_TOGGLE value:0 client:client];
    if (modifiers & (NSEventModifierFlagOption | NSEventModifierFlagCommand |
                     NSEventModifierFlagControl | NSEventModifierFlagShift)) {
        if (_marked) [self reset:client];
        return NO;
    }
    switch (event.keyCode) {
        case 49: return [self apply:LEXORA_SPACE value:0 client:client];
        case 51: return [self apply:LEXORA_BACKSPACE value:0 client:client];
        case 53: return [self apply:LEXORA_ESCAPE value:0 client:client];
        case 36: case 76: return [self apply:LEXORA_ENTER value:0 client:client];
        case 116: return [self apply:LEXORA_PREVIOUS value:0 client:client];
        case 121: return [self apply:LEXORA_NEXT value:0 client:client];
    }
    NSString *characters = event.charactersIgnoringModifiers;
    if (characters.length == 1) {
        const unichar ch = [characters characterAtIndex:0];
        if ((ch >= 'a' && ch <= 'z') || ch == '\'')
            return [self apply:LEXORA_LETTER value:ch client:client];
        if (ch >= '1' && ch <= '5')
            return [self apply:LEXORA_CHOOSE value:ch - '1' client:client];
    }
    if (_marked) [self reset:client];
    return NO;
}

- (void)commitComposition:(id)sender {
    if (!_marked || IsSecureEventInputEnabled() ||
        ![self apply:LEXORA_ENTER value:0 client:sender]) [self reset:sender];
    if (_marked) [self reset:sender];
}

- (NSArray *)candidates:(id)sender {
    return _choices ?: @[];
}

- (void)candidateSelected:(NSAttributedString *)candidate {
    id client = [self client];
    if (IsSecureEventInputEnabled() || !_choices.count || !candidate) {
        [self reset:client];
        return;
    }
    const NSUInteger index = [_choices indexOfObject:candidate.string];
    if (index != NSNotFound) [self apply:LEXORA_CHOOSE value:(uint32_t)index client:client];
}
@end

int main(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        NSBundle *bundle = NSBundle.mainBundle;
        NSString *connection = [bundle objectForInfoDictionaryKey:@"InputMethodConnectionName"];
        __attribute__((objc_precise_lifetime)) IMKServer *server = [[IMKServer alloc] initWithName:connection bundleIdentifier:bundle.bundleIdentifier];
        if (!server) return 1;
        [NSApp run];
        return 0;
    }
}
