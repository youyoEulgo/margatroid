# 伪代码格式
```text
模块：使用一级标题，只写当前设计涉及的部分

类型：使用二级标题，按私有、crate公开和公开分组
TypeName：中文类型名，可见性类型--类型说明
    field_name: RustType--中文字段名，字段说明
    method_name<Generic>(self, parameter: ParameterType) -> ReturnType
        中文方法名：可见性方法，解释参数和用途
        约束：使用标准Rust where约束；单个约束写在同一行
        行为：展开完整逻辑
    impl TraitName for TypeName
        TraitName：可见性trait实现
        trait_method_name(&self, parameter: ParameterType) -> ReturnType
            中文方法名：解释参数和用途
            行为：标准库trait的简单行为用一句话说明

函数：使用二级标题，按私有和公开分组，只列模块级自由函数
function_name<Generic>(parameter: ParameterType) -> ReturnType
    中文函数名：可见性函数，解释参数和用途
    约束：使用标准Rust where约束；单个约束写在同一行
    行为：展开完整逻辑

逻辑：使用二级标题，按执行顺序描述对象之间的调用关系
注释：字段注释使用--，类型、方法和函数的说明直接写在标题中
属性：Rust Attribute仅在实现时按需添加
边界：对外使用泛型和具体类型，内部使用类型擦除
```

# Error
## 类型
公开：
```text
CoreError：Core错误，公开枚举--描述core公开API能够识别的配置错误与状态错误
    AppAlreadyStarted
    ScheduleAlreadyExists { name: String }
    ScheduleNotFound { name: String }
    EntityCapacityExhausted
    panic(self) -> !
        终止：crate公开方法
        行为：使用自身Display描述触发panic
    impl fmt::Display for CoreError
        Display：公开trait实现
        fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result
            格式化错误：formatter接收稳定错误描述
            行为：输出包含错误类型与上下文的稳定错误描述
    impl std::error::Error for CoreError
        Error：公开trait实现
```

## 逻辑
```text
错误边界：
    可由调用者输入或当前公开状态判断的错误，使用CoreError统一描述
    保持链式调用的配置方法遇到CoreError时终止并报告对应错误
    锁中毒、擦除类型错配或内部计数冲突时直接panic，独立于CoreError处理
```

# Component
## 类型
私有：
```text
ErasedSparseColumn：擦除稀疏集合列，私有trait--擦除组件列的具体组件类型C，供ComponentRegistry统一持有
    继承：Any + Send + Sync + 'static
    remove_entity(&mut self, entity: Entity)
        移除实体：私有方法
        行为：移除并丢弃该Entity在当前列中的组件，组件缺失时直接返回
    as_any(&self) -> &dyn Any
        转换为Any只读引用：私有方法
        行为：返回当前组件列的&dyn Any
    as_any_mut(&mut self) -> &mut dyn Any
        转换为Any可变引用：私有方法
        行为：返回当前组件列的&mut dyn Any
```

公开：
```text
Component：组件，公开trait--实体可持有的数据类型
    继承：Send + Sync + 'static
    实现：由开发者为实体数据类型显式实现
```

crate公开：
```text
SparseColumn<C: Component>：稀疏集合列，crate公开结构体--连续存储单一具体组件类型C，通过Entity索引定位稠密数据
    sparse: Vec<Option<usize>>--稀疏索引，Entity索引到稠密位置的映射
    entities: Vec<Entity>--实体，与稠密组件一一对应
    components: Vec<C>--组件，同一具体类型的连续稠密数据
    new() -> Self
        构造：crate公开方法
        行为：构造三个数组均为空的稀疏集合列
    dense_index(&self, entity: Entity) -> Option<usize>
        定位稠密位置：私有方法
        行为：
            使用Entity索引查找稀疏索引中的稠密位置
            如果位置缺失，返回空
            比较稠密位置中Entity的代数
            如果代数相同，返回稠密位置，否则返回空
    insert(&mut self, entity: Entity, component: C)
        插入组件：crate公开方法
        行为：
            如果dense_index返回稠密位置，替换该位置的组件并返回
            扩展稀疏索引以容纳Entity索引
            将新稠密位置写入稀疏索引
            将Entity和组件追加到对应稠密数组
    get(&self, entity: Entity) -> Option<&C>
        读取组件：crate公开方法
        行为：返回dense_index定位的组件只读引用，定位失败时返回空
    get_mut(&mut self, entity: Entity) -> Option<&mut C>
        可变读取组件：crate公开方法
        行为：返回dense_index定位的组件可变引用，定位失败时返回空
    iter(&self) -> impl Iterator<Item = (&Entity, &C)>
        迭代组件：crate公开方法
        行为：按稠密数组顺序成对迭代Entity和组件的只读引用
    remove(&mut self, entity: Entity) -> Option<C>
        移除组件：crate公开方法
        行为：
            如果dense_index返回空，返回空，否则记录待移除稠密位置
            清空待移除Entity的稀疏索引
            分别对实体数组和组件数组的相同位置执行swap_remove
            如果原末尾Entity被移动到待移除位置，更新该Entity在稀疏索引中的稠密位置
            返回被移除组件
    impl<C: Component> ErasedSparseColumn for SparseColumn<C>
        擦除存储：私有泛型trait实现
        remove_entity(&mut self, entity: Entity)
            移除实体：调用remove并丢弃返回的组件
        as_any(&self) -> &dyn Any
            转换为Any只读引用：返回自身的&dyn Any
        as_any_mut(&mut self) -> &mut dyn Any
            转换为Any可变引用：返回自身的&mut dyn Any

ComponentRegistry：组件注册表，crate公开结构体--管理所有组件类型C对应的SparseColumn，Entity存活检查由World调用实体分配器完成
    columns: HashMap<TypeId, Box<dyn ErasedSparseColumn>>--组件列
    new() -> Self
        构造：crate公开方法
        行为：创建组件列集合为空的注册表
    insert<C: Component>(&mut self, entity: Entity, component: C)
        插入组件：crate公开泛型方法
        行为：
            获取C的TypeId
            获取对应的擦除稀疏集合列，缺失时创建并擦除稀疏集合列<C>
            将擦除稀疏集合列恢复为稀疏集合列<C>可变引用
            调用稀疏集合列<C>::insert
    get<C: Component>(&self, entity: Entity) -> Option<&C>
        读取组件：crate公开泛型方法
        行为：
            获取对应的擦除稀疏集合列
            将其恢复为稀疏集合列<C>只读引用
            返回稀疏集合列<C>::get的结果
            如果组件列缺失，返回空
    get_mut<C: Component>(&mut self, entity: Entity) -> Option<&mut C>
        可变读取组件：crate公开泛型方法
        行为：
            获取对应的擦除稀疏集合列
            将其恢复为稀疏集合列<C>可变引用
            返回稀疏集合列<C>::get_mut的结果
            如果组件列缺失，返回空
    iter<C: Component>(&self) -> impl Iterator<Item = (&Entity, &C)>
        迭代组件：crate公开泛型方法
        行为：恢复对应的稀疏集合列<C>并返回其只读迭代器，组件列缺失时返回空迭代器
    remove<C: Component>(&mut self, entity: Entity) -> Option<C>
        移除组件：crate公开泛型方法
        行为：
            获取对应的擦除稀疏集合列
            将其恢复为稀疏集合列<C>可变引用
            返回稀疏集合列<C>::remove的结果
            如果组件列缺失，返回空
    contains<C: Component>(&self, entity: Entity) -> bool
        检查组件：crate公开泛型方法
        行为：对应稀疏集合列<C>存在且能够定位该Entity时返回真，否则返回假
    remove_entity(&mut self, entity: Entity)
        移除实体的全部组件：crate公开方法
        行为：遍历所有擦除稀疏集合列并调用擦除稀疏集合列::remove_entity
    column<C: Component>(&self) -> Option<&SparseColumn<C>>
        恢复只读组件列：私有泛型方法
        行为：按C的TypeId取得擦除列并恢复为SparseColumn<C>，缺失时返回None
    column_mut<C: Component>(&mut self) -> Option<&mut SparseColumn<C>>
        恢复可变组件列：私有泛型方法
        行为：按C的TypeId取得擦除列并恢复为可变SparseColumn<C>，缺失时返回None
```

# Entity
## 类型
私有：
```text
EntitySlot：实体槽位，私有结构体--记录一个Entity索引的当前状态
    generation: u32--代数
    alive: bool--是否存活
```

公开：
```text
Entity：实体标识，公开元组结构体--带代数的实体标识，通过代数区分复用同一索引的新旧实体
    0: u64--标识，私有，高32位为代数，低32位为索引；仅在所属World内使用，持久化业务ID由业务层另行定义
    new(index: u32, generation: u32) -> Self
        构造：crate公开方法
        行为：将代数和索引组合为实体标识
    index(self) -> u32
        获取索引：公开方法
        行为：返回实体标识的低32位
    generation(self) -> u32
        获取代数：公开方法
        行为：返回实体标识的高32位
```

crate公开：
```text
EntityAllocator：实体分配器，crate公开结构体--分配和回收Entity标识
    slots: Vec<EntitySlot>--槽位，Entity索引对应的代数和存活状态
    free_indices: Vec<u32>--空闲索引，可以复用的Entity索引栈
    alive_count: usize--存活数量
    new() -> Self
        构造：crate公开方法
        行为：构造槽位和空闲索引均为空、存活数量为0的实体分配器
    allocate(&mut self) -> Entity
        分配：crate公开方法
        行为：
            如果存在空闲索引，弹出索引并将对应槽位标记为存活
            否则，使用槽位数量作为新索引
                如果新索引超过u32上限，终止并报告CoreError::EntityCapacityExhausted
                追加代数为0且存活的槽位
            存活数量加1
            返回使用该索引和槽位当前代数构造的Entity
    release(&mut self, entity: Entity) -> bool
        回收：crate公开方法
        行为：
            如果is_alive返回假，返回假
            将对应槽位的alive设为假
            存活数量减1
            如果代数可以加1，推进代数并将索引推入空闲索引
            如果代数已达上限，永久退役该索引
            返回真
    is_alive(&self, entity: Entity) -> bool
        检查存活：crate公开方法
        行为：仅当索引存在、槽位存活且代数相同时返回真
    len(&self) -> usize
        获取存活数量：crate公开方法
        行为：返回存活数量
    iter_alive(&self) -> impl Iterator<Item = Entity> + '_
        迭代存活实体：crate公开方法
        行为：遍历存活的实体槽位，使用槽位索引和当前代数构造并返回Entity

```

# Resource
## 类型
公开：
```text
Resource：资源，公开trait--按类型保存的单例数据，作用域限于当前World
    继承：Send + Sync + 'static
    实现：由开发者为World内单例类型显式实现
```

crate公开：
```text
ResourceRegistry：资源注册表，crate公开结构体--在当前World内按R持有单例
    resources: HashMap<TypeId, Box<dyn Any + Send + Sync>>--资源
    new() -> Self
        构造：crate公开方法
        行为：创建空资源注册表
    insert<R: Resource>(&mut self, resource: R)
        插入资源：crate公开泛型方法
        行为：擦除资源具体类型并按TypeId插入；已有同类型资源时替换旧资源
    get<R: Resource>(&self) -> Option<&R>
        读取资源：crate公开泛型方法
        行为：获取对应的类型擦除资源，恢复为&R并返回，缺失时返回空
    get_mut<R: Resource>(&mut self) -> Option<&mut R>
        可变读取资源：crate公开泛型方法
        行为：获取对应的类型擦除资源，恢复为&mut R并返回，缺失时返回空
    remove<R: Resource>(&mut self) -> Option<R>
        移除资源：crate公开泛型方法
        行为：移除对应的类型擦除资源，恢复为具体R并返回，缺失时返回空
    contains<R: Resource>(&self) -> bool
        检查资源：crate公开泛型方法
        行为：对应R的TypeId存在时返回真，否则返回假
```

# Event
## 类型
私有：
```text
QueuedEvent：排队事件，私有结构体--队列持有已构造、尚待System读取的普通事件
    body: Box<dyn ErasedEvent>--擦除事件体
    remaining_delay_frames: u64--到期前还需推进的事件帧数

ErasedEvent：擦除事件，crate公开trait--擦除事件具体类型，等待到期后在主线程恢复对应读取存储
    继承：Send + Sync + 'static
    push_into(self: Box<Self>, registry: &mut EventReadStorageRegistry)
        装填读取存储：私有方法
        行为：由具体事件类型E实现，调用registry.push转移事件所有权
    impl<E: Event> ErasedEvent for E
        事件类型E实现：私有泛型trait实现
        push_into(self: Box<Self>, registry: &mut EventReadStorageRegistry)
            装填读取存储：恢复事件所有权并调用registry.push

EventReadStorage<E: Event>：事件读取存储，私有结构体--持有单一类型的本次更新事件
    events: Vec<E>--本次更新事件
    new() -> Self
        构造事件存储：构造空事件数组
    push(&mut self, event: E)
        装填事件：取得事件体所有权并追加到数组
    impl<E: Event> ErasedEventReadStorage for EventReadStorage<E>
        required_name(&self) -> Option<&'static str>
            E::REQUIRES_LISTENER为真时返回Some(type_name::<E>())，否则返回None
        擦除存储：私有trait实现
        clear(&mut self)
            清空：清空本次更新事件但保留存储
        as_any(&self) -> &dyn Any
            转换为Any只读引用：返回自身
        as_any_mut(&mut self) -> &mut dyn Any
            转换为Any可变引用：返回自身

ErasedEventReadStorage：擦除事件读取存储，私有trait--统一持有各事件类型的读取存储
    继承：Any + Send + Sync + 'static
    required_name(&self) -> Option<&'static str>
        查询要求订阅的事件类型名：私有方法
    clear(&mut self)
        清空本次事件：私有方法
    as_any(&self) -> &dyn Any
        转换为Any只读引用：私有方法
    as_any_mut(&mut self) -> &mut dyn Any
        转换为Any可变引用：私有方法
```

crate公开：
```text
EventReadStorageRegistry：事件读取存储注册表，crate公开结构体--由World持有
    active: Vec<TypeId>--本帧读取存储中有事件的类型，crate公开
    storages: HashMap<TypeId, Box<dyn ErasedEventReadStorage>>--按事件TypeId索引的读取存储
    required_name(&self, id: &TypeId) -> Option<&'static str>
        按类型查找存储并调用required_name，缺失时返回None
    new() -> Self
        构造读取注册表：创建空注册表
    reader<E: Event>(&self) -> EventReader<'_, E>
        获取读取器：对应类型存在时返回该类型本次事件切片，否则返回空切片
    push<E: Event>(&mut self, event: E)
        装填事件：按TypeId创建或取得EventReadStorage<E>，若为空则将类型追加到active，再装入事件
    clear(&mut self)
        清理本次事件：排空active，逐类型清空对应读取存储，保留存储
```

公开：
```text
Event：事件，公开trait--可排入World事件队列并由System读取的已构造通知
    继承：Send + Sync + 'static
    const REQUIRES_LISTENER: bool = true--是否要求System订阅
    实现：由开发者为事件类型显式实现；操作结果由具名普通事件承载Result或其他结果数据，关联标识由调用方定义

EventSnapshot：事件快照，公开结构体--事件队列状态的只读克隆
    peak_event_count: usize--队列长度历史峰值
    total_enqueued: u64--累计入队数
    total_delivered: u64--累计移入ready的事件数
    normal_event_count: usize--队列中等待装入读取存储的事件数，包含延迟事件
    nearest_normal_event_delay: Option<u64>--到下一事件帧最近事件的剩余延迟

EventQueue：事件队列，公开结构体--由World持有，字段仅供内部使用
    queued: VecDeque<QueuedEvent>--已发送、待装入读取存储的普通事件
    snapshot: EventSnapshot--在事件队列锁内同步维护的队列快照
    new() -> Self
        构造队列：创建空队列、0个事件且最近延迟为空的快照
    snapshot(&self) -> EventSnapshot
        获取快照：克隆当前快照
    pull_events(&mut self, ready: &mut Vec<Box<dyn ErasedEvent>>)
        遍历调用开始时的队列长度；到期事件按顺序移入ready，每条扣减当前数量并饱和递增total_delivered，其余事件推进倒计时并留队，更新最近延迟
    send_event<E: Event>(&mut self, event: E)
        发送普通事件：调用send_event_after(event, 0)
    send_event_after<E: Event>(&mut self, event: E, extra_delay_frames: u64)
        延迟发送普通事件：将已构造事件和额外延迟追加至队尾，递增当前数量，饱和递增total_enqueued，按队列长度更新峰值，再更新最近延迟
    fast_forward(&mut self)
        快进：若最近延迟大于0，将所有延迟事件的剩余帧数统一减去最近延迟，并将最近延迟更新为0

EventEmitter：事件发射器，公开可克隆结构体--跨线程把已构造事件写入World事件队列
    queue: Arc<RwLock<EventQueue>>--共享事件队列
    new(queue: Arc<RwLock<EventQueue>>) -> Self
        构造发射器：保存共享队列
    emit_event<E: Event>(&self, event: E)
        发出事件：获取队列写锁并调用send_event
    emit_event_after<E: Event>(&self, event: E, delay: u64)
        延迟发出事件：获取队列写锁并调用send_event_after

EventReader<'a, E: Event>：事件读取器，公开结构体--System临时持有的本次更新事件共享视图
    events: &'a [E]--当前更新此类型的事件切片，首次出现该类型前返回空切片
    len(&self) -> usize
        读取数量：返回事件数
    is_empty(&self) -> bool
        检查为空：返回切片是否为空
    impl<'a, E: Event> IntoIterator for EventReader<'a, E>
        按值迭代：Item = &'a E；into_iter返回事件切片迭代器
    impl<'reader, 'storage, E: Event> IntoIterator for &'reader EventReader<'storage, E>
        按引用迭代：Item = &'reader E；into_iter返回事件切片迭代器
```

## 逻辑
```text
发出事件：
    World::emit_event(event)                 -> 将完整event排入队列
    World::emit_event_after(event, frames)   -> 将完整event排入队列并附延迟帧数
    跨线程发出事件通过EventEmitter，运行时需要唤醒时使用RuntimeEventSender
    队列只接收完整事件，每个事件表达已经发生的通知或结果

读取和推进事件：
    World::event_reader<E>()读取本次更新已装入存储的&E，同一批事件可由多个System读取
    每次tick先调用EventQueue::pull_events固定本帧到期批次，再在锁外清空上次读取存储
    到期事件按队列顺序转移到对应读取存储
    仍有延迟的事件递减延迟帧数并留在队列
    新发事件在后续tick装入读取存储
    fast_forward_tick将最近到期时间前移后执行一次正常tick

结果事件：
    操作结果由定义该操作的领域事件类型表达，按普通事件入队和读取
    结果事件按领域需要携带关联标识以及结果数据
    事件队列统一处理请求、结果和其他事件，领域层维护跨事件关联状态

性能及并发边界：
    EventQueue只保存完整事件，共享状态统一由队列锁保护，省去逐事件的Mutex
    EventEmitter与World共享一个队列锁，事件入队后即释放锁
    EventSnapshot与队列共用同一把锁和同一组计数，随入队、出队同步更新
    读取切片共享借用World本次更新的类型化存储，普通事件保留至下次更新
```

# World
## 类型
公开：
```text
World：ECS世界，公开结构体--统一持有并协调ECS数据
    entities: EntityAllocator--实体分配器，私有
    components: ComponentRegistry--组件注册表，私有
    resources: ResourceRegistry--资源注册表，私有
    query: Query--查询器，私有
    event_queue: Arc<RwLock<EventQueue>>--事件队列，私有
    ready_events: Vec<Box<dyn ErasedEvent>>--本帧到期事件的可复用缓冲区，私有
    event_registry: EventReadStorageRegistry--事件读取存储注册表，私有
    system_reads: Option<Arc<[TypeId]>>--当前调度调用允许读取的类型，初始为None，私有
    new() -> Self
        构造：公开方法
        行为：
            构造事件队列并放入写锁，初始化空ready_events
            分别构造实体分配器、组件注册表、资源注册表、Query和事件读取存储注册表
            返回持有以上字段的World
    impl Default for World
        Default：公开trait实现
        default() -> Self
            构造默认World：调用World::new
            行为：返回新World

    --实体与组件
    spawn(&mut self) -> Entity
        创建实体：公开方法
        行为：调用实体分配器::allocate并返回新Entity
    despawn(&mut self, entity: Entity) -> bool
        删除实体：公开方法
        行为：
            如果实体分配器::is_alive返回假，返回假
            调用组件注册表::remove_entity删除该Entity的全部组件
            调用实体分配器::release回收Entity
            返回真
    is_alive(&self, entity: Entity) -> bool
        检查实体存活：公开方法
        行为：返回实体分配器::is_alive的结果
    entity_count(&self) -> usize
        获取实体数量：公开方法
        行为：返回实体分配器::len的结果
    entity_iter(&self) -> impl Iterator<Item = Entity> + '_
        迭代存活实体：crate公开方法
        行为：返回实体分配器::iter_alive的结果，供Query构造排除类型的初始查询
    insert_component<C: Component>(&mut self, entity: Entity, component: C) -> bool
        插入组件：公开泛型方法
        行为：
            如果实体分配器::is_alive返回假，丢弃组件并返回假
            调用组件注册表::insert
            返回真
    get_component<C: Component>(&self, entity: Entity) -> Option<&C>
        读取组件：公开泛型方法
        行为：
            如果实体分配器::is_alive返回假，返回空
            返回组件注册表::get的结果
    get_component_mut<C: Component>(&mut self, entity: Entity) -> Option<&mut C>
        可变读取组件：公开泛型方法
        行为：
            如果实体分配器::is_alive返回假，返回空
            返回组件注册表::get_mut的结果
    remove_component<C: Component>(&mut self, entity: Entity) -> Option<C>
        移除组件：公开泛型方法
        行为：
            如果实体分配器::is_alive返回假，返回空
            返回组件注册表::remove的结果
    contains_component<C: Component>(&self, entity: Entity) -> bool
        检查组件：公开泛型方法
        行为：
            如果实体分配器::is_alive返回假，返回假
            返回组件注册表::contains的结果
    query_iter<C: Component>(&self) -> impl Iterator<Item = (&Entity, &C)>
        获取组件查询迭代器：crate公开泛型方法
        行为：返回组件注册表::iter的结果，供Query读取组件

    --查询
    query_with<C: Component>(&self) -> QueryResult<'_>
        查询包含组件的Entity：公开泛型方法
        行为：将&World传给Query::with并返回初始查询结果
    query_without<C: Component>(&self) -> QueryResult<'_>
        查询缺少指定组件的Entity：公开泛型方法
        行为：将&World传给Query::without并返回初始查询结果

    --资源
    insert_resource<R: Resource>(&mut self, resource: R)
        插入资源：公开泛型方法
        行为：调用资源注册表::insert注册或替换资源
    get_resource<R: Resource>(&self) -> Option<&R>
        读取资源：公开泛型方法
        行为：返回资源注册表::get的结果
    get_resource_mut<R: Resource>(&mut self) -> Option<&mut R>
        可变读取资源：公开泛型方法
        行为：返回资源注册表::get_mut的结果
    remove_resource<R: Resource>(&mut self) -> Option<R>
        移除资源：公开泛型方法
        行为：返回资源注册表::remove的结果
    contains_resource<R: Resource>(&self) -> bool
        检查资源：公开泛型方法
        行为：返回资源注册表::contains的结果

    --事件
    emit_event<E: Event>(&self, event: E)
        发出事件：公开泛型方法
        行为：获取事件队列写锁，调用事件队列::send_event后释放锁
    emit_event_after<E: Event>(&self, event: E, delay: u64)
        延迟发出事件：公开泛型方法
        行为：获取事件队列写锁，调用事件队列::send_event_after后释放锁
    event_emitter(&self) -> EventEmitter
        获取事件发射器：公开方法
        行为：克隆事件队列共享引用并构造事件发射器
    event_reader<E: Event>(&self) -> EventReader<'_, E>
        获取事件读取器：公开泛型方法
        行为：
            system_reads为Some且权限列表缺少E时panic，否则通过&World访问事件读取存储注册表
            调用事件读取存储注册表::reader获取指定E
            返回事件读取器
    active_events(&self) -> &[TypeId]
        获取本帧类型：crate公开方法，返回event_registry.active切片
    required_event_name(&self, id: &TypeId) -> Option<&'static str>
        查询要求订阅的类型名：crate公开方法，调用event_registry.required_name(id)
    run_system(&mut self, system: &mut dyn System, reads: Arc<[TypeId]>)
        执行系统：crate公开方法，用Some(reads)替换system_reads
        局部Scope持有World可变引用及原权限，调用system.run；Scope::drop在返回或panic展开时恢复原权限
    event_snapshot(&self) -> EventSnapshot
        获取事件快照：公开方法
        行为：获取事件队列读锁并调用事件队列::snapshot返回快照克隆，锁中毒时终止并报告错误
    fast_forward_events(&self)
        快进事件：公开方法
        行为：获取事件队列写锁并调用事件队列::fast_forward，锁中毒时终止并报告错误
    advance_event_frame(&mut self)
        跨事件帧：公开方法
        行为：system_reads为Some时panic，否则调用World::tick
        说明：本帧写入的事件在下一帧才可读，这是tick在System运行前完成的事；
            直接调用System的测试通过它在Schedule外跨越帧边界

    tick(&mut self)
        更新事件：crate公开方法
        行为：
            条件：通过&mut World调用
            获取事件队列写锁，锁中毒时终止并报告错误
            调用事件队列::pull_events将到期事件移入ready_events，递减队列中其余事件的倒计时
            释放事件队列写锁
            调用事件读取存储注册表::clear，析构旧事件；析构期间新发事件留待后续帧
            顺序drain ready_events，逐项调用push_into装入读取存储，保留缓冲区容量
```

# Query
## 类型
公开：
```text
QueryResult<'world>：查询结果，公开结构体--持有World共享借用和当前匹配Entity
    world: &'world World--World共享借用，私有
    entities: Vec<Entity>--查询结果，私有
    with<C: Component>(mut self) -> Self
        包含过滤：公开泛型方法
        行为：
            保留查询结果中拥有过滤组件类型C的Entity
            返回更新后的QueryResult
    without<C: Component>(mut self) -> Self
        排除过滤：公开泛型方法
        行为：
            从查询结果中排除拥有过滤组件类型C的Entity
            返回更新后的QueryResult
    result(self) -> Vec<Entity>
        取出结果：公开方法
        行为：消耗QueryResult并返回查询结果，结束对World的共享借用
```

crate公开：
```text
Query：查询器，crate公开单元结构体--由World持有的只读查询器，状态全部来自World
    new() -> Self
        构造：crate公开方法
        行为：构造单元结构体Query
    with<'world, C: Component>(&self, world: &'world World) -> QueryResult<'world>
        包含过滤：crate公开泛型方法
        行为：通过World::query_iter收集所有拥有组件类型C的Entity并构造QueryResult
    without<'world, C: Component>(&self, world: &'world World) -> QueryResult<'world>
        排除过滤：crate公开泛型方法
        行为：通过World::entity_iter收集所有缺少组件类型C的存活Entity并构造QueryResult
```

## 逻辑
```text
构造只读查询：
    World::query_with<C>
        将&World传给Query::with<C>
        Query通过World::query_iter<C>收集初始Entity
        返回持有&World和初始Entity的QueryResult
    World::query_without<C>
        将&World传给Query::without<C>
        Query通过World::entity_iter取得所有存活Entity
        排除拥有C的Entity
        返回持有&World和初始Entity的QueryResult

继续过滤只读查询：
    QueryResult::with<C>保留拥有该组件的Entity
    QueryResult::without<C>排除拥有该组件的Entity
    每次过滤消耗旧QueryResult并返回更新后的QueryResult

取出只读查询结果：
    QueryResult::result消耗QueryResult
    返回Vec<Entity>
    结束QueryResult对World的共享借用
```

# System
## 类型
公开：
```text
System：系统，公开trait--对World执行一次同步逻辑的最小单元
    继承：Send + 'static
    input(&self, input: &mut SystemInput)
        声明输入：注册时向input声明事件类型或always
    run(&mut self, world: &mut World)
        执行：公开方法
        行为：使用World执行一次System逻辑

SystemInput：系统输入，公开结构体，实现Default和Clone
    events: Vec<TypeId>--初始为空，crate公开
    always: bool--初始为假，crate公开
    on<E: Event>(&mut self) -> &mut Self
        若always为真则panic，否则按类型去重登记E并返回自身可变引用
    always(&mut self) -> &mut Self
        若events已有声明则panic，否则设置always为真并返回自身可变引用

system<F: FnMut(&mut World) + Send + 'static>(f: F) -> FunctionSystem<F>
    公开函数：用f与默认输入构造包装器
FunctionSystem<F>：同步函数包装器，公开结构体
    f: F--函数或闭包，私有
    input: SystemInput--输入声明，私有
    on<E: Event>(mut self) -> Self
        调用input.on::<E>()后返回自身
    always(mut self) -> Self
        调用input.always()后返回自身
    impl<F> System for FunctionSystem<F>
        约束：F: FnMut(&mut World) + Send + 'static
        input(&self, input: &mut SystemInput)
            将包装器保存的输入克隆到input
        run(&mut self, world: &mut World)
            执行：调用该同步函数或闭包，并传入world
```

## 逻辑
```text
执行System：
    调度方取得&mut World
    调用System::run
    System通过World公开API查询Entity并读写Component、Resource和Event
    System::run返回后结束对World的独占借用

约束：
    System只执行同步逻辑
    System仅在执行期间借用World
    Stage、排序、循环、帧推进、错误策略和领域流程由System外部组织
```

# Schedule
## 类型
crate公开：
```text
SchedulePlan：计划表，crate公开结构体--由App持有，组织单次Schedule和每帧Schedule的执行顺序
    snapshot: ScheduleSnapshot--调度统计，crate公开，初始全零
    warned: HashSet<TypeId>--已发出缺少订阅警告的类型，初始为空
    first_plan: Vec<(bool, usize)>--首帧计划，bool表示是否单次执行
    once: Vec<(String, Schedule)>--单次Schedule
    recurring: Vec<(String, Schedule)>--每帧Schedule
    started: bool--是否已启动
    run_plan: RunPlan--执行逻辑，初始指向first_run
    new() -> Self
        构造：crate公开方法
        行为：构造三个数组均为空、started为假且执行逻辑指向first_run的计划表
    add_schedule(&mut self, name: String) -> bool
        添加阶段：crate公开方法
        行为：
            如果已经启动或contains返回真，返回假
            将是否单次执行设为假，以每帧执行长度作为Schedule下标，推入首帧计划
            创建Schedule，与阶段名封装成元组，推入每帧执行
            返回真
    add_once_schedule(&mut self, name: String) -> bool
        添加单次阶段：crate公开方法
        行为：
            如果已经启动或contains返回真，返回假
            将是否单次执行设为真，以首帧执行长度作为Schedule下标，推入首帧计划
            创建once为真的Schedule，与阶段名封装成元组，推入首帧执行
            返回真
    contains(&self, name: &str) -> bool
        查询Schedule：crate公开方法
        行为：遍历首帧执行和每帧执行，存在同名阶段时返回真，否则返回假
    is_started(&self) -> bool
        检查启动状态：crate公开方法
        行为：返回是否已启动
    schedule_mut(&mut self, name: &str) -> Option<&mut Schedule>
        获取阶段：crate公开方法
        行为：
            如果已经启动，返回空
            依次在首帧执行和每帧执行中查找同名阶段
            找到时返回Schedule可变引用，否则返回空
    first_run(&mut self, world: &mut World)
        执行首帧计划表：私有方法
        行为：
            按首帧计划记录的类型和下标依次执行对应Schedule，每次返回后将其active长度累加到snapshot.active_systems
            清空首帧计划
            清空首帧执行
            将是否已启动设为真
            将执行逻辑改为continued_run
    continued_run(&mut self, world: &mut World)
        执行计划表：私有方法
        行为：按数组顺序执行每帧执行中的全部Schedule，每次返回后将其active长度累加到snapshot.active_systems
    has_listener(&self, id: &TypeId) -> bool
        查询订阅：crate公开方法，依次查找recurring和once中是否存在by_event含id的阶段
    run(&mut self, world: &mut World)
        执行：crate公开方法
        行为：
            遍历World::active_events，对has_listener为假的类型调用World::required_event_name
            若取得类型名且插入warned成功，调用tracing::warn，target为mecs::event，event字段为类型名
            清零snapshot.active_systems，调用执行逻辑指向的函数，并传入计划表和&mut World
            返回后饱和递增snapshot.total_frames
```

公开：
```text
RegisteredSystem = (Box<dyn System>, Arc<[TypeId]>)--系统与读取权限，私有类型别名
ScheduleSnapshot：调度快照，公开结构体
    registered_systems: usize--App累计注册的系统数，含单次阶段
    active_systems: usize--本次调度各阶段去重后执行的系统数之和
    total_frames: u64--已完成的调度帧数
Schedule：调度阶段，公开结构体--按注册顺序持有并执行System
    systems: Vec<RegisteredSystem>--已注册系统，私有
    once: bool--是否为单次阶段，私有
    by_event: HashMap<TypeId, Vec<usize>>--事件类型到系统下标的索引，私有
    unconditional: Vec<usize>--每次阶段运行都激活的系统下标，私有
    active: Vec<usize>--复用的激活下标缓冲区，私有
    new() -> Self
        构造：公开方法
        行为：调用Self::default()
    add_system<S: System>(&mut self, system: S) -> &mut Self
        添加System：公开泛型方法
        行为：调用一次system.input填充默认SystemInput，以systems长度为下标
            事件声明为空时要求once或always为真，否则panic；通过后将下标追加至unconditional
            有事件时将下标追加至by_event中各声明类型对应的数组
            将装箱的System与声明类型的共享切片追加至systems，返回Schedule可变引用
    run(&mut self, world: &mut World)
        执行：公开方法
        行为：按执行Schedule逻辑激活并依次调用World::run_system
    impl Default for Schedule
        Default：公开trait实现
        default() -> Self
            派生默认值：once为假，所有集合为空
```

## 逻辑
```text
执行计划表：
    调用计划表::run
    run调用执行逻辑指向的函数
    第一次调用时执行逻辑指向first_run
        遍历首帧计划
        根据是否单次执行和Schedule下标，从对应数组取得Schedule
        调用Schedule::run
        清空首帧计划和首帧执行
        标记计划表已启动
        将执行逻辑改为continued_run
    后续调用时执行逻辑指向continued_run
        遍历每帧执行
        依次调用Schedule::run

执行Schedule：
    将unconditional复制到active，对World::active_events返回的每个类型追加by_event命中的下标
    对active按下标升序排序并去重，依次取得对应系统和读取权限
    调用World::run_system，传入系统可变引用和读取权限的Arc克隆
    前一个System返回后再执行下一个System

约束：
    Schedule只按注册顺序串行执行System
    Stage、循环、帧推进、排序依赖、并行执行、panic捕获和执行报告属于Schedule外部职责
```

# App
## 类型
公开：
```text
App：应用，公开结构体--持有World和计划表的ECS组合根
    world: World--World，私有
    schedules: SchedulePlan--计划表，私有
    new() -> Self
        构造：公开方法
        行为：构造World和计划表并返回App

    --world
    world(&self) -> &World
        读取World：公开方法
        行为：返回&World
    world_mut(&mut self) -> &mut World
        可变读取World：公开方法
        行为：返回&mut World

    --Plugin
    add_plugin<P: Plugin>(&mut self, plugin: P) -> &mut Self
        添加Plugin：公开泛型方法
        行为：
            如果计划表::is_started返回真，终止并报告CoreError::AppAlreadyStarted
            调用Plugin::build转移Plugin所有权并传入App可变引用
            Plugin配置完成后返回App可变引用

    --计划表
    add_schedule(&mut self, name: String) -> &mut Self
        添加阶段：公开方法
        行为：
            调用计划表::add_schedule
            如果计划表已经启动，终止并报告CoreError::AppAlreadyStarted
            如果阶段重名，终止并报告CoreError::ScheduleAlreadyExists
            返回App可变引用
    add_once_schedule(&mut self, name: String) -> &mut Self
        添加单次阶段：公开方法
        行为：
            调用计划表::add_once_schedule
            如果计划表已经启动，终止并报告CoreError::AppAlreadyStarted
            如果阶段重名，终止并报告CoreError::ScheduleAlreadyExists
            返回App可变引用
    contains_schedule(&self, name: &str) -> bool
        查询Schedule：公开方法
        行为：调用计划表::contains并返回结果
    add_system<S: System>(&mut self, schedule: &str, system: S) -> &mut Self
        添加System：公开泛型方法
        行为：
            调用计划表::schedule_mut查找阶段
            如果计划表已经启动，终止并报告CoreError::AppAlreadyStarted
            如果阶段缺失，终止并报告CoreError::ScheduleNotFound
            调用Schedule::add_system转移System所有权，成功后递增计划表的snapshot.registered_systems
            返回App可变引用

    has_listener<E: Event>(&self) -> bool
        查询订阅：公开方法，以TypeId::of::<E>()调用计划表::has_listener
    check_listener<E: Event>(&self) -> Result<(), &'static str>
        检查订阅：公开方法，E::REQUIRES_LISTENER为真且订阅数为0时返回Err(type_name::<E>())，否则返回Ok(())
    schedule_snapshot(&self) -> ScheduleSnapshot
        获取调度快照：公开方法，复制计划表的snapshot

    tick(&mut self)
        执行一次更新：公开方法
        行为：
            调用World::tick更新事件
            调用计划表::run执行本次更新的全部Schedule
    fast_forward_tick(&mut self)
        快进并执行一次更新：公开方法
        行为：
            调用World::fast_forward_events快进事件倒计时
            调用App::tick推进事件并执行全部Schedule
    impl Default for App
        Default：公开trait实现
        default() -> Self
            构造默认App：调用App::new
            行为：返回新App
```

## 逻辑
```text
推进App：
    App::tick调用World::tick
    World完成事件倒计时推进和到期事件装填
    App::tick调用计划表::run
    计划表通过当前执行逻辑运行首帧计划或每帧Schedule
    Schedule依次执行激活的System
    所有激活的System执行完成后App::tick返回

快进App：
    App::fast_forward_tick调用World::fast_forward_events
    App::fast_forward_tick调用App::tick
```

# Plugin
## 类型
公开：
```text
Plugin：插件，公开trait--在App启动前完成一组功能配置的一次性对象
    build(self, app: &mut App)
        构建：公开方法
        行为：取得Plugin所有权并配置App
    impl<F> Plugin for F
        配置函数实现：公开泛型trait实现
        约束：F: FnOnce(&mut App)
        build(self, app: &mut App)
            构建：调用该配置函数或闭包，并传入app
```

## 逻辑
```text
挂载Plugin：
    App::add_plugin取得Plugin所有权
    如果App已经启动，终止并报告CoreError::AppAlreadyStarted
    调用Plugin::build并传入App可变引用
    Plugin通过App公开API注册Schedule、System以及World数据
    build返回后销毁Plugin，App保留装配结果

约束：
    Plugin只负责启动前配置
    每帧由调度器执行已注册的System
    依赖排序、卸载和运行时生命周期回调属于Plugin外部职责
```
