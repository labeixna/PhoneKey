#import <Foundation/Foundation.h>
#import <CoreBluetooth/CoreBluetooth.h>

typedef void (*BleDataCallback)(const uint8_t *data, size_t len);
typedef void (*BleStateCallback)(int32_t state);

static NSString *const kServiceUUID = @"A7B90001-3E2D-4C1A-9F8B-1D2E3F4A5B6C";
static NSString *const kRxCharUUID  = @"A7B90002-3E2D-4C1A-9F8B-1D2E3F4A5B6C";
static NSString *const kTxCharUUID  = @"A7B90003-3E2D-4C1A-9F8B-1D2E3F4A5B6C";

// State codes:
// 0 = initializing, 1 = advertising (ready), 2 = connected, 3 = unavailable/unauthorized

@interface PKBlePeripheral : NSObject <CBPeripheralManagerDelegate>
@property (nonatomic, strong) CBPeripheralManager *manager;
@property (nonatomic, strong) dispatch_queue_t queue;
@property (nonatomic, strong) CBMutableCharacteristic *rxChar;
@property (nonatomic, strong) CBMutableCharacteristic *txChar;
@property (nonatomic, strong) NSString *localName;
@property (nonatomic, strong) NSMutableArray<NSData *> *pendingChunks;
@property (nonatomic, assign) BOOL subscribed;
@property (nonatomic, assign) BleDataCallback dataCallback;
@property (nonatomic, assign) BleStateCallback stateCallback;
@end

@implementation PKBlePeripheral

- (instancetype)initWithName:(NSString *)name
                dataCallback:(BleDataCallback)dataCb
               stateCallback:(BleStateCallback)stateCb {
    self = [super init];
    if (self) {
        _localName = name;
        _dataCallback = dataCb;
        _stateCallback = stateCb;
        _pendingChunks = [NSMutableArray array];
        _subscribed = NO;
        _queue = dispatch_queue_create("com.phonekeyboard.ble", DISPATCH_QUEUE_SERIAL);
        _manager = [[CBPeripheralManager alloc] initWithDelegate:self queue:_queue options:@{
            CBPeripheralManagerOptionShowPowerAlertKey: @NO
        }];
    }
    return self;
}

- (void)notifyState:(int32_t)state {
    if (self.stateCallback) {
        self.stateCallback(state);
    }
}

- (void)peripheralManagerDidUpdateState:(CBPeripheralManager *)peripheral {
    if (peripheral.state == CBManagerStatePoweredOn) {
        CBUUID *serviceUUID = [CBUUID UUIDWithString:kServiceUUID];
        CBUUID *rxUUID = [CBUUID UUIDWithString:kRxCharUUID];
        CBUUID *txUUID = [CBUUID UUIDWithString:kTxCharUUID];

        self.rxChar = [[CBMutableCharacteristic alloc]
            initWithType:rxUUID
              properties:(CBCharacteristicPropertyWrite | CBCharacteristicPropertyWriteWithoutResponse)
                   value:nil
             permissions:CBAttributePermissionsWriteable];

        self.txChar = [[CBMutableCharacteristic alloc]
            initWithType:txUUID
              properties:(CBCharacteristicPropertyNotify | CBCharacteristicPropertyRead)
                   value:nil
             permissions:CBAttributePermissionsReadable];

        CBMutableService *service = [[CBMutableService alloc] initWithType:serviceUUID primary:YES];
        service.characteristics = @[self.rxChar, self.txChar];

        [peripheral removeAllServices];
        [peripheral addService:service];
    } else if (peripheral.state == CBManagerStatePoweredOff ||
               peripheral.state == CBManagerStateUnauthorized ||
               peripheral.state == CBManagerStateUnsupported) {
        self.subscribed = NO;
        [self notifyState:3];
    } else {
        [self notifyState:0];
    }
}

- (void)peripheralManager:(CBPeripheralManager *)peripheral
            didAddService:(CBService *)service
                    error:(NSError *)error {
    if (error != nil) {
        [self notifyState:3];
        return;
    }
    CBUUID *serviceUUID = [CBUUID UUIDWithString:kServiceUUID];
    [peripheral startAdvertising:@{
        CBAdvertisementDataServiceUUIDsKey: @[serviceUUID],
        CBAdvertisementDataLocalNameKey: self.localName ?: @"Phone Keyboard"
    }];
}

- (void)peripheralManagerDidStartAdvertising:(CBPeripheralManager *)peripheral
                                       error:(NSError *)error {
    if (error == nil) {
        [self notifyState:self.subscribed ? 2 : 1];
    } else {
        [self notifyState:3];
    }
}

- (void)peripheralManager:(CBPeripheralManager *)peripheral
                  central:(CBCentral *)central
didSubscribeToCharacteristic:(CBCharacteristic *)characteristic {
    self.subscribed = YES;
    [self.pendingChunks removeAllObjects];
    [self notifyState:2];
}

- (void)peripheralManager:(CBPeripheralManager *)peripheral
                  central:(CBCentral *)central
didUnsubscribeFromCharacteristic:(CBCharacteristic *)characteristic {
    self.subscribed = NO;
    [self.pendingChunks removeAllObjects];
    [self notifyState:1];
}

- (void)peripheralManager:(CBPeripheralManager *)peripheral
  didReceiveWriteRequests:(NSArray<CBATTRequest *> *)requests {
    for (CBATTRequest *req in requests) {
        if ([req.characteristic.UUID isEqual:self.rxChar.UUID] && req.value.length > 0) {
            if (self.dataCallback) {
                self.dataCallback((const uint8_t *)req.value.bytes, (size_t)req.value.length);
            }
        }
        [peripheral respondToRequest:req withResult:CBATTErrorSuccess];
    }
}

- (void)flushQueue {
    if (!self.subscribed || self.txChar == nil) {
        [self.pendingChunks removeAllObjects];
        return;
    }
    while (self.pendingChunks.count > 0) {
        NSData *chunk = self.pendingChunks.firstObject;
        BOOL sent = [self.manager updateValue:chunk
                            forCharacteristic:self.txChar
                         onSubscribedCentrals:nil];
        if (sent) {
            [self.pendingChunks removeObjectAtIndex:0];
        } else {
            break;
        }
    }
}

- (void)peripheralManagerIsReadyToUpdateSubscribers:(CBPeripheralManager *)peripheral {
    [self flushQueue];
}

- (void)sendBytes:(const uint8_t *)bytes length:(size_t)length {
    if (bytes == NULL || length == 0) return;
    NSData *payload = [NSData dataWithBytes:bytes length:length];
    dispatch_async(self.queue, ^{
        if (!self.subscribed || self.txChar == nil) return;
        const NSUInteger chunkSize = 160;
        NSUInteger offset = 0;
        while (offset < payload.length) {
            NSUInteger len = MIN(chunkSize, payload.length - offset);
            NSData *slice = [payload subdataWithRange:NSMakeRange(offset, len)];
            [self.pendingChunks addObject:slice];
            offset += len;
        }
        [self flushQueue];
    });
}

@end

static PKBlePeripheral *gPeripheral = nil;

void pk_ble_start(const char *local_name, BleDataCallback data_cb, BleStateCallback state_cb) {
    NSString *name = local_name ? [NSString stringWithUTF8String:local_name] : @"Phone Keyboard";
    gPeripheral = [[PKBlePeripheral alloc] initWithName:name
                                           dataCallback:data_cb
                                          stateCallback:state_cb];
}

void pk_ble_send(const uint8_t *data, size_t len) {
    if (gPeripheral != nil) {
        [gPeripheral sendBytes:data length:len];
    }
}
