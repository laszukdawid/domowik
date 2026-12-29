import 'package:flutter/foundation.dart';
import 'package:flutter/painting.dart';

import 'model_drop.dart';

class _NoopDropSubscription implements ModelDropSubscription {
  @override
  void dispose() {}
}

ModelDropSubscription registerModelDropListener({
  required ValueChanged<bool> onHoverChanged,
  required ValueChanged<DroppedModelFile> onDrop,
  required ValueChanged<String> onError,
  bool Function(Offset clientPosition)? canAcceptDrop,
  Object? Function(Offset clientPosition)? captureDropContext,
}) => _NoopDropSubscription();
