#import <AVFoundation/AVFoundation.h>
#import <Foundation/Foundation.h>
#import <Speech/Speech.h>
#include <math.h>
#include <stdint.h>

typedef void (*VoiceEventCallback)(
    const char *kind,
    const char *text,
    float level,
    void *user_data
);

@interface AGYVoiceController : NSObject
@property (nonatomic, strong) dispatch_queue_t queue;
@property (nonatomic, strong) AVAudioEngine *audioEngine;
@property (nonatomic, strong) SFSpeechRecognizer *recognizer;
@property (nonatomic, strong) SFSpeechAudioBufferRecognitionRequest *request;
@property (nonatomic, strong) SFSpeechRecognitionTask *task;
@property (nonatomic, copy) NSString *latestTranscript;
@property (nonatomic, assign) BOOL active;
@property (nonatomic, assign) BOOL stopping;
@property (nonatomic, assign) BOOL finalEmitted;
@property (nonatomic, assign) uint64_t sessionGen;
@property (nonatomic, assign) double lastLevelEmitTime;
@property (nonatomic, assign) VoiceEventCallback callback;
@property (nonatomic, assign) void *userData;
@end

@implementation AGYVoiceController

+ (instancetype)shared {
    static AGYVoiceController *instance = nil;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        instance = [[AGYVoiceController alloc] init];
    });
    return instance;
}

- (instancetype)init {
    self = [super init];
    if (self) {
        _queue = dispatch_queue_create("com.agentdance.studio.voice", DISPATCH_QUEUE_SERIAL);
    }
    return self;
}

- (void)emitKind:(const char *)kind text:(NSString *)text level:(float)level {
    VoiceEventCallback cb = self.callback;
    void *ud = self.userData;
    if (!cb) return;
    cb(kind, text ? text.UTF8String : NULL, level, ud);
}

- (void)teardownEngine {
    if (self.audioEngine) {
        @try {
            if (self.audioEngine.isRunning) {
                [self.audioEngine stop];
            }
            [self.audioEngine.inputNode removeTapOnBus:0];
        } @catch (NSException *exception) {
            (void)exception;
        }
        self.audioEngine = nil;
    }
}

- (void)teardownAll {
    [self teardownEngine];
    if (self.request) {
        [self.request endAudio];
        self.request = nil;
    }
    if (self.task) {
        [self.task cancel];
        self.task = nil;
    }
    self.recognizer = nil;
    self.latestTranscript = nil;
    self.active = NO;
    self.stopping = NO;
    self.finalEmitted = NO;
}

- (void)startWithLocale:(NSString *)localeId
               callback:(VoiceEventCallback)cb
               userData:(void *)userData {
    dispatch_async(self.queue, ^{
        if (self.active) {
            [self teardownAll];
        }
        self.sessionGen += 1;
        uint64_t gen = self.sessionGen;
        self.callback = cb;
        self.userData = userData;
        self.active = YES;
        self.stopping = NO;
        self.finalEmitted = NO;
        self.latestTranscript = nil;
        self.lastLevelEmitTime = 0;

        AVAuthorizationStatus micStatus =
            [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio];
        if (micStatus == AVAuthorizationStatusDenied ||
            micStatus == AVAuthorizationStatusRestricted) {
            self.active = NO;
            [self emitKind:"error" text:@"microphone_denied" level:0.0f];
            return;
        }

        void (^afterMic)(BOOL) = ^(BOOL micGranted) {
            dispatch_async(self.queue, ^{
                if (gen != self.sessionGen) return;
                if (!micGranted) {
                    self.active = NO;
                    [self emitKind:"error" text:@"microphone_denied" level:0.0f];
                    return;
                }
                [self checkSpeechAndStart:localeId gen:gen];
            });
        };

        if (micStatus == AVAuthorizationStatusNotDetermined) {
            [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio
                                     completionHandler:afterMic];
        } else {
            afterMic(YES);
        }
    });
}

- (void)checkSpeechAndStart:(NSString *)localeId gen:(uint64_t)gen {
    SFSpeechRecognizerAuthorizationStatus speechStatus =
        [SFSpeechRecognizer authorizationStatus];
    if (speechStatus == SFSpeechRecognizerAuthorizationStatusDenied ||
        speechStatus == SFSpeechRecognizerAuthorizationStatusRestricted) {
        self.active = NO;
        [self emitKind:"error" text:@"speech_denied" level:0.0f];
        return;
    }

    void (^afterSpeech)(SFSpeechRecognizerAuthorizationStatus) =
        ^(SFSpeechRecognizerAuthorizationStatus status) {
            dispatch_async(self.queue, ^{
                if (gen != self.sessionGen) return;
                if (status != SFSpeechRecognizerAuthorizationStatusAuthorized) {
                    self.active = NO;
                    [self emitKind:"error" text:@"speech_denied" level:0.0f];
                    return;
                }
                [self beginRecognitionWithLocale:localeId gen:gen];
            });
        };

    if (speechStatus == SFSpeechRecognizerAuthorizationStatusNotDetermined) {
        [SFSpeechRecognizer requestAuthorization:afterSpeech];
    } else {
        afterSpeech(speechStatus);
    }
}

- (void)beginRecognitionWithLocale:(NSString *)localeId gen:(uint64_t)gen {
    SFSpeechRecognizer *recognizer = nil;
    if (localeId.length > 0) {
        NSLocale *locale = [NSLocale localeWithLocaleIdentifier:localeId];
        recognizer = [[SFSpeechRecognizer alloc] initWithLocale:locale];
    }
    if (!recognizer || !recognizer.isAvailable) {
        recognizer = [[SFSpeechRecognizer alloc] init];
    }
    if (!recognizer || !recognizer.isAvailable) {
        self.active = NO;
        [self emitKind:"error" text:@"recognizer_unavailable" level:0.0f];
        return;
    }

    SFSpeechAudioBufferRecognitionRequest *request =
        [[SFSpeechAudioBufferRecognitionRequest alloc] init];
    request.shouldReportPartialResults = YES;
    request.taskHint = SFSpeechRecognitionTaskHintDictation;
    if (@available(macOS 13.0, *)) {
        request.addsPunctuation = YES;
    }

    AVAudioEngine *engine = [[AVAudioEngine alloc] init];
    AVAudioInputNode *inputNode = engine.inputNode;
    AVAudioFormat *format = [inputNode outputFormatForBus:0];
    if (!format || format.sampleRate <= 0 || format.channelCount == 0) {
        self.active = NO;
        [self emitKind:"error" text:@"no_microphone" level:0.0f];
        return;
    }

    self.recognizer = recognizer;
    self.request = request;
    self.audioEngine = engine;

    __weak typeof(self) weakSelf = self;
    [inputNode installTapOnBus:0
                    bufferSize:1024
                        format:format
                         block:^(AVAudioPCMBuffer *buffer, AVAudioTime *when) {
                             (void)when;
                             __strong typeof(weakSelf) strongSelf = weakSelf;
                             if (!strongSelf) return;
                             [request appendAudioPCMBuffer:buffer];

                             // Compute normalized RMS audio level (~15 Hz)
                             if (buffer.floatChannelData && buffer.frameLength > 0) {
                                 double now = CFAbsoluteTimeGetCurrent();
                                 if (now - strongSelf.lastLevelEmitTime >= 0.065) {
                                     strongSelf.lastLevelEmitTime = now;
                                     const float *samples = buffer.floatChannelData[0];
                                     AVAudioFrameCount frames = buffer.frameLength;
                                     float sum = 0.0f;
                                     for (AVAudioFrameCount i = 0; i < frames; i++) {
                                         float s = samples[i];
                                         sum += s * s;
                                     }
                                     float rms = sqrtf(sum / (float)frames);
                                     // Map typical speech RMS (0.005..0.15) to 0..1
                                     float norm = fminf(1.0f, fmaxf(0.0f, (rms - 0.004f) * 8.0f));
                                     [strongSelf emitKind:"level" text:nil level:norm];
                                 }
                             }
                         }];

    [engine prepare];
    NSError *startError = nil;
    if (![engine startAndReturnError:&startError]) {
        NSString *msg = startError.localizedDescription ?: @"audio_engine_failed";
        [self teardownAll];
        [self emitKind:"error" text:msg level:0.0f];
        return;
    }

    self.task = [recognizer
        recognitionTaskWithRequest:request
                     resultHandler:^(SFSpeechRecognitionResult *result, NSError *error) {
                         dispatch_async(self.queue, ^{
                             if (gen != self.sessionGen) return;

                             if (result) {
                                 NSString *text = result.bestTranscription.formattedString ?: @"";
                                 self.latestTranscript = text;
                                 if (result.isFinal) {
                                     self.finalEmitted = YES;
                                     [self emitKind:"final" text:text level:0.0f];
                                     [self teardownAll];
                                     [self emitKind:"stopped" text:nil level:0.0f];
                                     return;
                                 } else {
                                     [self emitKind:"partial" text:text level:0.0f];
                                 }
                             }

                             if (error) {
                                 if (self.stopping) {
                                     if (!self.finalEmitted && self.latestTranscript.length > 0) {
                                         self.finalEmitted = YES;
                                         [self emitKind:"final"
                                                   text:self.latestTranscript
                                                  level:0.0f];
                                     }
                                     [self teardownAll];
                                     [self emitKind:"stopped" text:nil level:0.0f];
                                     return;
                                 }
                                 // Ignore benign "no speech detected" (code 1110) if still running or empty
                                 NSInteger code = error.code;
                                 if (code == 1110 || code == 203 || code == 216) {
                                     if (!self.finalEmitted && self.latestTranscript.length > 0) {
                                         self.finalEmitted = YES;
                                         [self emitKind:"final"
                                                   text:self.latestTranscript
                                                  level:0.0f];
                                     }
                                     [self teardownAll];
                                     [self emitKind:"stopped" text:nil level:0.0f];
                                     return;
                                 }
                                 NSString *msg = error.localizedDescription ?: @"speech_error";
                                 [self teardownAll];
                                 [self emitKind:"error" text:msg level:0.0f];
                             }
                         });
                     }];

    [self emitKind:"started" text:nil level:0.0f];
}

- (void)stop {
    dispatch_async(self.queue, ^{
        if (!self.active || self.stopping) return;
        uint64_t gen = self.sessionGen;
        self.stopping = YES;
        [self teardownEngine];
        if (self.request) {
            [self.request endAudio];
        }

        // Wait briefly for SFSpeechRecognizer to emit the punctuated final transcript.
        dispatch_after(
            dispatch_time(DISPATCH_TIME_NOW, (int64_t)(700 * NSEC_PER_MSEC)),
            self.queue,
            ^{
                if (gen != self.sessionGen || !self.active) return;
                if (!self.finalEmitted && self.latestTranscript.length > 0) {
                    self.finalEmitted = YES;
                    [self emitKind:"final" text:self.latestTranscript level:0.0f];
                }
                [self teardownAll];
                [self emitKind:"stopped" text:nil level:0.0f];
            }
        );
    });
}

- (void)cancel {
    dispatch_async(self.queue, ^{
        self.sessionGen += 1;
        BOOL wasActive = self.active;
        [self teardownAll];
        if (wasActive) {
            [self emitKind:"stopped" text:nil level:0.0f];
        }
    });
}

@end

void agy_voice_start(const char *locale_id, VoiceEventCallback cb, void *user_data) {
    NSString *locale = locale_id ? [NSString stringWithUTF8String:locale_id] : nil;
    [[AGYVoiceController shared] startWithLocale:locale callback:cb userData:user_data];
}

void agy_voice_stop(void) {
    [[AGYVoiceController shared] stop];
}

void agy_voice_cancel(void) {
    [[AGYVoiceController shared] cancel];
}
